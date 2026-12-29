//! Executing one bash command: spawn `bash -lc <cmd>` in its own process group,
//! stream tagged output, and reap it OS-authoritatively.
//!
//! [`run_command`] is the shared runner the HTTP [`server`](crate::server)
//! drives — once per request (foreground) or per background job. Completion and
//! the exit code come from OS process-wait — never an in-band sentinel — so
//! nothing the command prints can fake "I'm done."

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use misanthropic::tool::bash::{
    Chunk, ErrorKind, ProtocolError, Reply, Stream,
};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

/// Where and how to run one command. The HTTP [`server`](crate::server) builds
/// this per request (foreground) or per background job.
pub(crate) struct RunParams<'a> {
    /// The shell to drive, run as a login shell (`-lc`).
    pub shell: &'a Path,
    /// The directory the command starts in.
    pub cwd: &'a Path,
    /// The shell command to run.
    pub command: &'a str,
    /// Kill (and report a timeout) after this many seconds, if `Some(>0)`.
    pub timeout_secs: Option<u64>,
    /// Hard per-command output cap before truncation.
    pub max_output_bytes: usize,
    /// Grace period after SIGTERM before SIGKILL.
    pub grace: Duration,
    /// When `Some`, capture the command's final `$PWD` to this private path.
    pub cwd_capture: Option<&'a Path>,
    /// What ends the run: the shell, or everything that holds its output.
    pub until: Until,
}

/// When a command that leaves processes behind (`server &`) is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Until {
    /// Once the shell exits: a foreground command, which must not hold its
    /// caller for as long as the server it started runs. What is left behind
    /// lives on, and [`RunDone::left_behind`] says so.
    ShellExits,
    /// Once nothing holds the output any more: a background job, which the
    /// timeout and the cancel can reach until then.
    OutputCloses,
}

/// The terminal facts of a [`run_command`]; the caller composes the
/// [`Outcome`](misanthropic::tool::bash::Outcome) (it owns the
/// `job`/`cursor`/`advice` fields).
pub(crate) struct RunDone {
    /// The exit code, or 128 plus the number of the signal that killed the
    /// shell, as a shell reports it for its own children.
    pub exit: Option<i32>,
    /// Whether the command was killed for exceeding its timeout.
    pub timed_out: bool,
    /// Whether output was truncated at the byte cap.
    pub truncated: bool,
    /// Whether a process still holds the output, which is discarded from here
    /// on.
    pub left_behind: bool,
    /// The captured final cwd, if `cwd_capture` was set. It may be gone.
    pub new_cwd: Option<PathBuf>,
    /// A spawn failure, if the child never started.
    pub spawn_error: Option<ProtocolError>,
}

/// How long to read on once the shell has exited (or the group was killed) and
/// something still holds the output: enough for what was already written.
const DRAIN: Duration = Duration::from_millis(500);

/// Run one command to completion, streaming tagged [`Chunk`]s on `tx`. Returns
/// the terminal facts. If `cancel` fires (the consumer dropped — e.g. an SSE
/// client disconnected, or a background `kill`), the process group is signalled
/// and reaped early.
///
/// With [`RunDone::left_behind`], chunks may still be sent after this returns:
/// stop receiving at the outcome. The output is read on regardless, so that
/// writing it doesn't kill the process (`SIGPIPE`) or block it.
pub(crate) async fn run_command(
    params: RunParams<'_>,
    id: u64,
    tx: &UnboundedSender<Reply>,
    cancel: Option<oneshot::Receiver<()>>,
) -> RunDone {
    let script = match params.cwd_capture {
        // Twice: the trap also covers an `exit`, and the last line a command
        // that sets an exit trap of its own.
        Some(p) => {
            let save = format!(
                "pwd > {} 2>/dev/null",
                single_quote(&p.to_string_lossy())
            );
            format!(
                "trap {} EXIT; {}\n__bashd_ec=$?; {save}; exit $__bashd_ec",
                single_quote(&save),
                params.command,
            )
        }
        None => params.command.to_string(),
    };

    // Build via std so we can set the process group with the *safe*
    // `process_group(0)` (no `pre_exec`/unsafe), then adopt into tokio.
    let mut std_cmd = std::process::Command::new(params.shell);
    std_cmd
        .arg("-lc")
        .arg(&script)
        .current_dir(params.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    std_cmd.process_group(0);
    let mut cmd = tokio::process::Command::from(std_cmd);
    cmd.kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return RunDone {
                exit: None,
                timed_out: false,
                truncated: false,
                left_behind: false,
                new_cwd: None,
                spawn_error: Some(ProtocolError {
                    kind: ErrorKind::Spawn,
                    message: format!(
                        "failed to spawn {:?} in {:?}: {e}",
                        params.shell, params.cwd
                    ),
                }),
            };
        }
    };
    // The child leads its own group (pgid == pid), so signalling the pgid
    // reaches the whole tree it spawns.
    let pgid = child.id().map(|p| Pid::from_raw(p as i32));

    let budget = Arc::new(Budget::new(params.max_output_bytes));
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let out_task = tokio::spawn(read_stream(
        id,
        Stream::Stdout,
        stdout,
        tx.clone(),
        budget.clone(),
    ));
    let err_task = tokio::spawn(read_stream(
        id,
        Stream::Stderr,
        stderr,
        tx.clone(),
        budget.clone(),
    ));

    // Resolves once nothing holds the output any more.
    let closed = async { tokio::join!(out_task, err_task) };
    let timeout = async {
        match params.timeout_secs {
            Some(secs) if secs > 0 => {
                tokio::time::sleep(Duration::from_secs(secs)).await
            }
            _ => std::future::pending().await,
        }
    };
    let cancelled = async {
        match cancel {
            // Fired or dropped: either way the consumer is done with us.
            Some(cancel) => cancel.await.unwrap_or(()),
            None => std::future::pending().await,
        }
    };
    tokio::pin!(closed, timeout, cancelled);

    let mut end = tokio::select! {
        _ = child.wait() => End::Shell,
        _ = &mut timeout => End::TimedOut,
        _ = &mut cancelled => End::Cancelled,
    };
    // The shell is gone, but what it left behind may hold the output.
    if end == End::Shell {
        let follow = params.until == Until::OutputCloses;
        end = tokio::select! {
            _ = &mut closed => End::Output,
            _ = tokio::time::sleep(DRAIN), if !follow => End::Shell,
            _ = &mut timeout, if follow => End::TimedOut,
            _ = &mut cancelled => End::Cancelled,
        };
    }
    if matches!(end, End::TimedOut | End::Cancelled) {
        stop(&mut child, pgid, params.grace).await;
    }
    let left_behind = match end {
        End::Output => false,
        End::Shell => true,
        // Only what left the group (`setsid`) can have outlived it.
        End::TimedOut | End::Cancelled => {
            tokio::time::timeout(DRAIN, closed).await.is_err()
        }
    };
    // Reaped by now, so this only reads the status.
    let exit = child.wait().await.ok().and_then(|status| {
        status.code().or(status.signal().map(|signal| 128 + signal))
    });

    let new_cwd = params.cwd_capture.and_then(|p| {
        let captured = std::fs::read_to_string(p).ok().and_then(|c| {
            let trimmed = c.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        });
        let _ = std::fs::remove_file(p);
        captured
    });

    RunDone {
        exit,
        timed_out: end == End::TimedOut,
        truncated: budget.exceeded(),
        left_behind,
        new_cwd,
        spawn_error: None,
    }
}

/// What ended a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// The shell exited, and nothing holds its output.
    Output,
    /// The shell exited, and something still holds its output.
    Shell,
    /// The timeout fired first.
    TimedOut,
    /// The consumer cancelled first.
    Cancelled,
}

/// Stop the whole group: SIGTERM, `grace` for it to go, then SIGKILL for
/// whatever is left of it, also when the shell itself went at once.
async fn stop(
    child: &mut tokio::process::Child,
    pgid: Option<Pid>,
    grace: Duration,
) {
    let Some(pgid) = pgid else { return };
    // A signal fails only when there is no one left to get it.
    let _ = killpg(pgid, Signal::SIGTERM);
    let gone = async {
        let _ = child.wait().await;
        while killpg(pgid, None).is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    if tokio::time::timeout(grace, gone).await.is_err() {
        let _ = killpg(pgid, Signal::SIGKILL);
        let _ = child.wait().await;
    }
}

/// A command's output cap, shared by its two streams.
struct Budget {
    remaining: AtomicUsize,
    exceeded: AtomicBool,
}

impl Budget {
    fn new(bytes: usize) -> Self {
        Self {
            remaining: AtomicUsize::new(bytes),
            exceeded: AtomicBool::new(false),
        }
    }

    /// How many of `wanted` bytes are within the budget, now spent.
    fn take(&self, wanted: usize) -> usize {
        let before = self
            .remaining
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                Some(remaining.saturating_sub(wanted))
            })
            .unwrap_or_else(|remaining| remaining);
        if before < wanted {
            self.exceeded.store(true, Ordering::SeqCst);
        }
        wanted.min(before)
    }

    /// Whether output was cut.
    fn exceeded(&self) -> bool {
        self.exceeded.load(Ordering::SeqCst)
    }
}

/// Drain a child stream, emitting [`Chunk`]s until EOF and stopping forwarding
/// once the shared `budget` is exhausted (but still draining, so the child never
/// blocks on a full pipe).
async fn read_stream<R: AsyncRead + Unpin>(
    id: u64,
    stream: Stream,
    mut reader: R,
    tx: UnboundedSender<Reply>,
    budget: Arc<Budget>,
) {
    let send = |data: String| {
        if !data.is_empty() {
            // No receiver: the run is over, and only draining is left.
            let _ = tx.send(Reply::Chunk(Chunk { id, stream, data }));
        }
    };
    let mut buf = vec![0u8; 8192];
    let mut held = Vec::new();
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = budget.take(n);
                send(decode(&mut held, &buf[..take]));
                if take < n {
                    // The rest of the character is past the cap.
                    held.clear();
                }
            }
        }
    }
    send(String::from_utf8_lossy(&held).into_owned());
}

/// Decode `held` and then `bytes`, replacing what is invalid. A character they
/// end inside of is held for the next read, which has the rest of it.
fn decode(held: &mut Vec<u8>, bytes: &[u8]) -> String {
    held.extend_from_slice(bytes);
    let unfinished = held
        .utf8_chunks()
        .last()
        .map(|chunk| chunk.invalid())
        .filter(|tail| {
            // `None`: not an invalid sequence, but the start of a valid one.
            std::str::from_utf8(tail).is_err_and(|e| e.error_len().is_none())
        })
        .map_or(0, <[u8]>::len);
    let rest = held.split_off(held.len() - unfinished);
    let whole = std::mem::replace(held, rest);
    String::from_utf8_lossy(&whole).into_owned()
}

/// Single-quote a string for safe interpolation into a `bash -lc` script.
fn single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::sync::mpsc;

    /// Drive [`run_command`] for `command`, returning its [`Chunk`] replies and
    /// the terminal [`RunDone`].
    async fn run(
        command: &str,
        timeout_secs: Option<u64>,
        max_output_bytes: usize,
    ) -> (Vec<Reply>, RunDone) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let done = run_command(
            RunParams {
                shell: Path::new("/bin/bash"),
                cwd: &std::env::temp_dir(),
                command,
                timeout_secs,
                max_output_bytes,
                grace: Duration::from_secs(5),
                cwd_capture: None,
                until: Until::ShellExits,
            },
            0,
            &tx,
            None,
        )
        .await;
        drop(tx);
        let mut replies = Vec::new();
        while let Ok(reply) = rx.try_recv() {
            replies.push(reply);
        }
        (replies, done)
    }

    fn stdout_text(replies: &[Reply]) -> String {
        replies
            .iter()
            .filter_map(|r| match r {
                Reply::Chunk(c) if matches!(c.stream, Stream::Stdout) => {
                    Some(c.data.as_str())
                }
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn echoes_stdout_and_exit_zero() {
        let (replies, done) = run("echo hello", None, 10 << 20).await;
        assert!(stdout_text(&replies).contains("hello"));
        assert_eq!(done.exit, Some(0));
        assert!(!done.timed_out);
    }

    #[tokio::test]
    async fn nonzero_exit_is_reported() {
        let (_replies, done) = run("exit 3", None, 10 << 20).await;
        assert_eq!(done.exit, Some(3));
    }

    #[tokio::test]
    async fn stderr_is_tagged_separately() {
        let (replies, _done) = run("echo oops 1>&2", None, 10 << 20).await;
        let err: String = replies
            .iter()
            .filter_map(|r| match r {
                Reply::Chunk(c) if matches!(c.stream, Stream::Stderr) => {
                    Some(c.data.as_str())
                }
                _ => None,
            })
            .collect();
        assert!(err.contains("oops"), "stderr was: {err:?}");
    }

    #[tokio::test]
    async fn output_is_capped() {
        let (replies, done) =
            run("head -c 100000 /dev/zero | tr '\\0' 'x'", None, 16).await;
        assert!(done.truncated, "should have truncated");
        // And we did not buffer the whole 100k.
        assert!(stdout_text(&replies).len() <= 16);
    }

    #[tokio::test]
    async fn times_out_long_command() {
        let (_replies, done) = run("sleep 30", Some(1), 10 << 20).await;
        assert!(done.timed_out, "sleep 30 should time out");
    }

    #[tokio::test]
    async fn captures_final_cwd() {
        let capture = std::env::temp_dir()
            .join(format!("bashd-test-cwd-{}", std::process::id()));
        let _ = std::fs::remove_file(&capture);
        let (tx, _rx) = mpsc::unbounded_channel();
        let done = run_command(
            RunParams {
                shell: Path::new("/bin/bash"),
                cwd: &std::env::temp_dir(),
                command: "cd /",
                timeout_secs: None,
                max_output_bytes: 10 << 20,
                grace: Duration::from_secs(5),
                cwd_capture: Some(&capture),
                until: Until::ShellExits,
            },
            0,
            &tx,
            None,
        )
        .await;
        assert_eq!(done.new_cwd.as_deref(), Some(Path::new("/")));
    }

    /// The bug: one read's worth of bytes was decoded alone, so a character
    /// that fell across two reads became replacement characters.
    #[tokio::test]
    async fn characters_split_across_reads_survive() {
        for (bytes, text) in [
            ("aé日🦀".as_bytes(), "aé日🦀"),
            // Invalid bytes, and a character the stream ends inside of.
            (b"a\xffb\xe6\x97", "a\u{fffd}b\u{fffd}"),
        ] {
            // Holds one byte at a time, so every read is of one.
            let (mut writer, reader) = tokio::io::duplex(1);
            let (tx, mut rx) = mpsc::unbounded_channel();
            let budget = Arc::new(Budget::new(bytes.len()));
            let read = read_stream(0, Stream::Stdout, reader, tx, budget);
            let write = async move { writer.write_all(bytes).await.unwrap() };
            tokio::join!(read, write);
            let replies: Vec<_> =
                std::iter::from_fn(|| rx.try_recv().ok()).collect();
            assert_eq!(stdout_text(&replies), text);
        }
    }

    #[tokio::test]
    async fn the_cap_does_not_split_a_character() {
        let (replies, done) = run("printf 'éé'", None, 3).await;
        assert!(done.truncated);
        assert_eq!(stdout_text(&replies), "é");
    }

    /// The bug: death by signal was reported as no exit code at all, which
    /// reads as success.
    #[tokio::test]
    async fn death_by_signal_is_a_nonzero_exit() {
        let (_, done) = run("kill -SEGV $$", None, 10 << 20).await;
        assert_eq!(done.exit, Some(128 + 11));
    }
}
