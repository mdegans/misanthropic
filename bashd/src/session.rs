//! Executing one bash command: spawn `bash -lc <cmd>` in a session of its own,
//! stream tagged output, and reap it OS-authoritatively.
//!
//! [`run_command`] is the shared runner the HTTP [`server`](crate::server)
//! drives — once per request (foreground) or per background job. Completion and
//! the exit code come from OS process-wait — never an in-band sentinel — so
//! nothing the command prints can fake "I'm done."

use std::collections::HashSet;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use misanthropic::tool::bash::{
    Chunk, ErrorKind, ProtocolError, Reply, Stream,
};
use nix::sys::signal::{Signal, kill, killpg};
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
    /// Where the command's session is noted, for a restart to stop.
    pub sessions: &'a Sessions,
}

/// The sessions of the commands run so far, as far as something still runs in
/// them: a command over since long may have left a server behind.
///
/// A session and not a process group, as `timeout` and `set -m` put what they
/// run in groups of its own. Only another session (`setsid`) is out of reach.
/// Off Linux, where nothing says which session a process is in, it is the
/// command's own group alone.
pub(crate) struct Sessions {
    /// The `setsid` program. Starting a session here would take `unsafe`.
    #[cfg(target_os = "linux")]
    setsid: PathBuf,
    /// Each by the pid of the shell that leads it.
    running: Mutex<HashSet<Pid>>,
}

impl Sessions {
    /// None so far. An error if there is no `setsid` to start one with.
    pub(crate) fn new() -> std::io::Result<Self> {
        Ok(Self {
            #[cfg(target_os = "linux")]
            setsid: std::env::split_paths(
                &std::env::var_os("PATH").unwrap_or_default(),
            )
            .map(|dir| dir.join("setsid"))
            .find(|path| path.is_file())
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "no `setsid` in the PATH, to run commands with",
                )
            })?,
            running: Mutex::default(),
        })
    }

    /// A command that runs `shell` in a new session, which has its pid.
    fn command(&self, shell: &Path) -> std::process::Command {
        // Not a group leader, or `setsid` would fork, and have another pid.
        #[cfg(target_os = "linux")]
        {
            let mut command = std::process::Command::new(&self.setsid);
            command.arg(shell);
            command
        }
        #[cfg(not(target_os = "linux"))]
        {
            let mut command = std::process::Command::new(shell);
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
            command
        }
    }

    /// Note a new command's session, and forget those that are gone: once
    /// nothing is left in one, its number may be used again.
    fn add(&self, session: Pid) {
        let mut running = crate::server::lock(&self.running);
        running.retain(|session| !groups_of(*session).is_empty());
        running.insert(session);
    }

    /// Stop every session, as a timeout does: SIGTERM, `grace`, SIGKILL.
    /// Returns once what was in them is gone or killed.
    pub(crate) async fn stop_all(&self, grace: Duration) {
        let sessions = std::mem::take(&mut *crate::server::lock(&self.running));
        let mut stops: tokio::task::JoinSet<()> = sessions
            .into_iter()
            .map(|session| stop_session(session, grace))
            .collect();
        while stops.join_next().await.is_some() {}
    }
}

/// The process groups in `session` that something still runs in.
#[cfg(target_os = "linux")]
fn groups_of(session: Pid) -> HashSet<Pid> {
    let Ok(processes) = std::fs::read_dir("/proc") else {
        // The one group that is known without looking.
        return HashSet::from_iter(is_alive(session).then_some(session));
    };
    processes
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            name.as_encoded_bytes().iter().all(u8::is_ascii_digit)
        })
        // One that is gone by now is no longer of interest.
        .filter_map(|entry| std::fs::read(entry.path().join("stat")).ok())
        .filter_map(|stat| group_and_session(&String::from_utf8_lossy(&stat)))
        .filter(|(_, of)| *of == session)
        .map(|(group, _)| group)
        .collect()
}

/// The process groups in `session` that something still runs in.
#[cfg(not(target_os = "linux"))]
fn groups_of(session: Pid) -> HashSet<Pid> {
    HashSet::from_iter(is_alive(session).then_some(session))
}

/// The process group and the session in a `/proc/<pid>/stat`, unless the
/// process is dead and only waits to be reaped.
#[cfg(target_os = "linux")]
fn group_and_session(stat: &str) -> Option<(Pid, Pid)> {
    // `pid (name) state ppid pgrp session …`, where the name is whatever the
    // process chose, parentheses and spaces included.
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_ascii_whitespace();
    let state = fields.next()?;
    let mut ids = fields.skip(1).map(|id| id.parse().ok().map(Pid::from_raw));
    let ids = (ids.next()??, ids.next()??);
    (!matches!(state, "Z" | "X")).then_some(ids)
}

/// Whether a process is left in the group.
fn is_alive(pgid: Pid) -> bool {
    killpg(pgid, None).is_ok()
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
/// client disconnected, or a background `kill`), its session is signalled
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

    let mut std_cmd = params.sessions.command(params.shell);
    std_cmd
        .arg("-lc")
        .arg(&script)
        .current_dir(params.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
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
                spawn_error: Some(ProtocolError::new(
                    ErrorKind::Spawn,
                    format!(
                        "failed to spawn {:?} in {:?}: {e}",
                        params.shell, params.cwd
                    ),
                )),
            };
        }
    };
    // The child leads its own session (sid == pid), which has the whole tree
    // it spawns.
    let session = child.id().map(|p| Pid::from_raw(p as i32));
    if let Some(session) = session {
        params.sessions.add(session);
    }

    let budget = Arc::new(Budget::new(params.max_output_bytes));
    // Neither can panic, because both were set to `Stdio::piped()` above and
    // nothing has taken them since.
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
        stop(&mut child, session, params.grace).await;
    }
    let left_behind = match end {
        End::Output => false,
        End::Shell => true,
        // Only what left the session (`setsid`) can have outlived it.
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

/// [`stop_session`], and reap the shell that leads it.
async fn stop(
    child: &mut tokio::process::Child,
    session: Option<Pid>,
    grace: Duration,
) {
    let Some(session) = session else { return };
    // Just spawned, it may not lead a session yet. Its pid is its own until
    // it is reaped, which `id` says.
    if child.id().is_some() && groups_of(session).is_empty() {
        let _ = kill(session, Signal::SIGTERM);
    }
    let shell = async {
        if tokio::time::timeout(grace, child.wait()).await.is_err() {
            // Wherever it is: waiting for it must end.
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
    };
    tokio::join!(shell, stop_session(session, grace));
}

/// Stop the whole session: SIGTERM, `grace` for it to go, then SIGKILL for
/// whatever is left of it, also when the shell itself went at once.
async fn stop_session(session: Pid, grace: Duration) {
    const PAUSE: Duration = Duration::from_millis(20);

    let signal = |signal| {
        for group in groups_of(session) {
            // It fails only when there is no one left to get it.
            let _ = killpg(group, signal);
        }
    };
    let gone = async || {
        while !groups_of(session).is_empty() {
            tokio::time::sleep(PAUSE).await;
        }
    };
    signal(Signal::SIGTERM);
    if tokio::time::timeout(grace, gone()).await.is_ok() {
        return;
    }
    // Again for what was started between a look and the signal, but not for
    // ever: the kernel may hold on to one.
    for _ in 0..50 {
        signal(Signal::SIGKILL);
        tokio::time::sleep(PAUSE).await;
        if groups_of(session).is_empty() {
            return;
        }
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
            let _ = tx.send(Reply::Chunk(Chunk::new(id, stream, data)));
        }
    };
    let mut buf = vec![0u8; 8192];
    let mut held = Vec::new();
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = budget.take(n);
                // Can't panic, because `take` is at most `n`, and a read
                // is of at most `buf.len()` bytes.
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
    // Neither can panic, because `unfinished` is the length of a part of
    // `held`.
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
                grace: Duration::from_secs(1),
                cwd_capture: None,
                until: Until::ShellExits,
                sessions: &Sessions::new().unwrap(),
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

    #[cfg(target_os = "linux")]
    #[test]
    fn stat_lines_are_read_past_the_name() {
        let ids = |stat| {
            group_and_session(stat).map(|(g, s)| (g.as_raw(), s.as_raw()))
        };
        assert_eq!(ids("7 (sleep) S 1 5 3 0 -1"), Some((5, 3)));
        assert_eq!(ids("7 (a) R 9 9 9) S 1 5 3 0"), Some((5, 3)));
        assert_eq!(ids("7 (sleep) Z 1 5 3 0"), None, "dead");
        for broken in ["", "7 (sleep", "7 (sleep) S 1 5", "7 (a) S 1 x 3"] {
            assert_eq!(ids(broken), None, "{broken}");
        }
    }

    /// The bug: once the shell's process was in another group, no signal
    /// reached it, and the timeout waited for it to end by itself.
    #[tokio::test]
    async fn a_timeout_reaches_a_shell_that_changed_its_group() {
        let command = "set -m; sleep 20 & exec perl -e \
                       '$SIG{TERM} = \"IGNORE\"; setpgrp(0, $ARGV[0]); \
                       sleep 20' $!";
        let begun = std::time::Instant::now();
        let (_, done) = run(command, Some(1), 10 << 20).await;
        assert!(done.timed_out);
        assert!(begun.elapsed() < Duration::from_secs(5), "held");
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
                sessions: &Sessions::new().unwrap(),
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
