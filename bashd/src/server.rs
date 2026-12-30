//! The HTTP/SSE front-end: an [axum] router over a TCP listener that turns the
//! same [`Session`](crate::session) command logic into per-request streams and
//! background jobs.
//!
//! The host reaches this over a published `127.0.0.1` port (see the misanthropic
//! `tool::bash::docker` sandbox). Every command is its own request — *connection
//! = correlation* — so concurrency is just independent handlers and there is no
//! single-pipe demux.
//!
//! - `GET /`                → a bare [`Ready`] handshake.
//! - `POST /run` (Command)  → foreground: an SSE stream of [`event::CHUNK`]s then
//!   a terminal [`event::OUTCOME`]; background: spawns a job writing output to a
//!   container-side file and emits a single outcome (`job` set) immediately.
//! - `GET /jobs/{id}`       → `poll`: chunks since `?cursor=` then an outcome.
//! - `GET /jobs/{id}/wait`  → like poll, but follows the job to completion
//!   (soft `?timeout=` → terminal `running: true`).
//! - `POST /jobs/{id}/kill` → signal the job's session (TERM→grace→KILL).
//! - `POST /killall`        → signal every live job (teardown helper).

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use async_stream::stream;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use misanthropic::tool::bash::{
    Command, ErrorKind, Known, Outcome, ProtocolError, Ready, Reply,
    TlsServerMaterial, event,
};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};

use crate::session::{RunParams, Sessions, Until, run_command};

/// Static configuration the server runs commands under (from the daemon's CLI).
pub struct ServeConfig {
    /// The shell to drive, run as a login shell (`-lc`).
    pub shell: PathBuf,
    /// Where commands start (and the `restart` reset target).
    pub workdir: PathBuf,
    /// Whether foreground commands carry the working directory across calls.
    pub persist_cwd: bool,
    /// Hard per-command output cap before truncation.
    pub max_output_bytes: usize,
    /// Grace period after SIGTERM before SIGKILL.
    pub grace: Duration,
}

/// Shared state behind every handler.
pub struct AppState {
    shell: PathBuf,
    workdir: PathBuf,
    persist_cwd: bool,
    max_output_bytes: usize,
    grace: Duration,
    /// The persist-cwd working directory, carried across foreground commands.
    /// Locked only to read/write the path, never across the command itself.
    cwd: Mutex<Cwd>,
    /// Live background jobs, keyed by id.
    jobs: Mutex<HashMap<u64, JobEntry>>,
    /// What `restart` stops: every command's session.
    sessions: Sessions,
    /// Where background jobs stream their output, and cwd-capture temp files go.
    jobs_dir: PathBuf,
    /// Allocates background job ids (monotonic, starting at 1).
    next_job: AtomicU64,
    /// Makes cwd-capture temp paths unique.
    seq: AtomicU64,
}

/// The persisted working directory.
struct Cwd {
    path: PathBuf,
    /// How often `restart` has reset it. A command from before the last time
    /// no longer has a say in it, however late it ends.
    restarts: u64,
}

impl AppState {
    /// A new state, creating a private (per-instance) jobs directory.
    pub fn new(config: ServeConfig) -> std::io::Result<Self> {
        static INSTANCE: AtomicU64 = AtomicU64::new(0);
        let jobs_dir = std::env::temp_dir().join(format!(
            "bashd-jobs-{}-{}",
            std::process::id(),
            INSTANCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&jobs_dir)?;
        Ok(Self {
            shell: config.shell,
            workdir: config.workdir.clone(),
            persist_cwd: config.persist_cwd,
            max_output_bytes: config.max_output_bytes,
            grace: config.grace,
            cwd: Mutex::new(Cwd {
                path: config.workdir,
                restarts: 0,
            }),
            jobs: Mutex::new(HashMap::new()),
            sessions: Sessions::new()?,
            jobs_dir,
            next_job: AtomicU64::new(0),
            seq: AtomicU64::new(0),
        })
    }
}

/// The shared, lock-free handles a `poll`/`wait` reads after dropping the
/// registry lock.
struct JobShared {
    /// NDJSON [`Reply`] lines the background drainer appends to.
    out_path: PathBuf,
    /// `Some(terminal outcome)` once the job has finished, else `None`.
    done: watch::Receiver<Option<Outcome>>,
}

/// A live background job in the registry.
struct JobEntry {
    shared: Arc<JobShared>,
    /// Firing (or dropping) this signals the runner to TERM→grace→KILL the
    /// group — the same path an SSE disconnect uses. Taken by `kill`/`killall`.
    cancel: Option<oneshot::Sender<()>>,
    /// The drainer task; kept so it isn't detached (and is reaped on teardown).
    _handle: tokio::task::JoinHandle<()>,
}

/// Lock a [`Mutex`], recovering from poisoning (impossible under `panic=abort`,
/// but this keeps the handlers panic-free regardless).
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The router, with `state` installed.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(handshake))
        .route("/run", post(run))
        .route("/jobs/{id}", get(poll))
        .route("/jobs/{id}/wait", get(wait))
        .route("/jobs/{id}/kill", post(kill))
        .route("/killall", post(killall))
        .with_state(state)
}

/// Serve the router on `listener` over mutual TLS until the process ends. `tls`
/// is the per-container PKI the host fed in over stdin; `bashd` presents the
/// server cert and requires a client cert chaining to the same CA.
pub async fn serve(
    listener: std::net::TcpListener,
    config: ServeConfig,
    tls: TlsServerMaterial,
) -> std::io::Result<()> {
    let state = Arc::new(AppState::new(config)?);
    let tls_config = crate::tls::server_config(&tls)?;
    // rustls now owns parsed copies of the certs/key; wipe the source PEMs.
    drop(tls);
    let rustls = axum_server::tls_rustls::RustlsConfig::from_config(tls_config);
    axum_server::from_tcp_rustls(listener, rustls)?
        .serve(router(state).into_make_service())
        .await
}

/// `GET /` — the readiness/handshake the host polls with backoff.
async fn handshake(State(s): State<Arc<AppState>>) -> Json<Ready> {
    Json(Ready::new(
        env!("CARGO_PKG_VERSION"),
        s.shell.display().to_string(),
        s.persist_cwd,
    ))
}

/// `POST /run` — run a [`Command`] (foreground stream, background receipt, or a
/// `restart`).
async fn run(
    State(s): State<Arc<AppState>>,
    Json(command): Json<Command>,
) -> Response {
    match command {
        Command::Known(Known::Run {
            command,
            background,
            timeout_secs,
        }) => {
            let command = command.into_owned();
            if background == Some(true) {
                let id = spawn_job(&s, command, timeout_secs);
                sse_one(Outcome::default().job(id).running(true))
            } else {
                run_foreground(&s, command, timeout_secs)
            }
        }
        // `restart` stops the background jobs and whatever else a command
        // left running, and resets the persist cwd. In a task of its own, so
        // that a disconnect doesn't leave it half done.
        Command::Known(Known::Restart { .. }) => {
            let restart = tokio::spawn(async move {
                signal_all(&s);
                s.sessions.stop_all(s.grace).await;
                let mut cwd = lock(&s.cwd);
                cwd.path = s.workdir.clone();
                cwd.restarts = cwd.restarts.wrapping_add(1);
            });
            if let Err(e) = restart.await {
                return sse_one(failed(
                    ErrorKind::Other,
                    format!("the restart failed: {e}"),
                ));
            }
            sse_one(Outcome::default().exit(0))
        }
        // poll/kill have their own endpoints; the host never routes them here.
        other => sse_one(failed(
            ErrorKind::Unsupported,
            format!("/run does not accept {other:?}"),
        )),
    }
}

/// Run a foreground command, streaming its output as SSE. Dropping the response
/// (client disconnect) drops the held `cancel`, which stops the command's session.
fn run_foreground(
    s: &Arc<AppState>,
    command: String,
    timeout_secs: Option<u64>,
) -> Response {
    let (tx, mut rx) = mpsc::unbounded_channel::<Reply>();
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();

    let state = s.clone();
    let shell = s.shell.clone();
    let persist = s.persist_cwd;
    let max = s.max_output_bytes;
    let grace = s.grace;
    let (start_cwd, restarts) = if persist {
        let mut cwd = lock(&s.cwd);
        // Without the workdir there is nowhere to go, as the spawn will say.
        if !cwd.path.is_dir() && cwd.path != s.workdir {
            // Refused, not run elsewhere: `rm -r *` was meant for there.
            let gone = std::mem::replace(&mut cwd.path, s.workdir.clone());
            return sse_one(failed(
                ErrorKind::Spawn,
                format!(
                    "the command was not run: {}",
                    cwd_reset(&gone, &s.workdir)
                ),
            ));
        }
        (cwd.path.clone(), cwd.restarts)
    } else {
        (s.workdir.clone(), 0)
    };
    let cwd_capture = persist.then(|| {
        let n = s.seq.fetch_add(1, Ordering::Relaxed);
        s.jobs_dir.join(format!("cwd-{}-{n}", std::process::id()))
    });

    tokio::spawn(async move {
        let done = run_command(
            RunParams {
                shell: &shell,
                cwd: &start_cwd,
                command: &command,
                timeout_secs,
                max_output_bytes: max,
                grace,
                cwd_capture: cwd_capture.as_deref(),
                until: Until::ShellExits,
                sessions: &state.sessions,
            },
            0,
            &tx,
            Some(cancel_rx),
        )
        .await;
        let new_cwd = done.new_cwd.clone();
        let mut outcome = outcome_from(done);
        if let Some(new) = new_cwd {
            let mut cwd = lock(&state.cwd);
            if cwd.restarts != restarts {
                // A restart has reset it since.
            } else if new.is_dir() {
                cwd.path = new;
            } else if new != state.workdir {
                cwd.path = state.workdir.clone();
                advise(&mut outcome, cwd_reset(&new, &state.workdir));
            }
        }
        let _ = tx.send(Reply::Outcome(outcome));
    });

    let body = stream! {
        // Hold `cancel`: dropping this generator (client disconnect or normal
        // end) drops it, which the runner observes to reap an in-flight child.
        let _cancel = cancel_tx;
        while let Some(reply) = rx.recv().await {
            yield Ok::<Event, Infallible>(reply_event(&reply));
            // What the command left behind may still be writing.
            if matches!(reply, Reply::Outcome(_)) {
                break;
            }
        }
    };
    Sse::new(body).into_response()
}

/// Spawn a background job: it streams output to a container-side file and flips
/// its `done` watch when finished. Returns its id.
fn spawn_job(
    s: &Arc<AppState>,
    command: String,
    timeout_secs: Option<u64>,
) -> u64 {
    let id = s.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let out_path = s.jobs_dir.join(format!("{id}.ndjson"));
    let (done_tx, done_rx) = watch::channel(None::<Outcome>);
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    let shared = Arc::new(JobShared {
        out_path: out_path.clone(),
        done: done_rx,
    });

    let state = s.clone();
    let shell = s.shell.clone();
    // Background jobs always start at the workdir — they never touch the
    // foreground persist-cwd state (no cross-job cwd races).
    let cwd = s.workdir.clone();
    let max = s.max_output_bytes;
    let grace = s.grace;

    let handle = tokio::spawn(async move {
        let (tx, mut rx) = mpsc::unbounded_channel::<Reply>();
        // Writer: append each Reply as an NDJSON line to the job file. At the
        // first error it stops, and what follows is discarded.
        let writer = tokio::spawn(async move {
            let mut f = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&out_path)
                .await?;
            while let Some(reply) = rx.recv().await {
                let mut line = serde_json::to_vec(&reply)?;
                line.push(b'\n');
                f.write_all(&line).await?;
                f.flush().await?;
                if matches!(reply, Reply::Outcome(_)) {
                    break;
                }
            }
            std::io::Result::Ok(())
        });

        let done = run_command(
            RunParams {
                shell: &shell,
                cwd: &cwd,
                command: &command,
                timeout_secs,
                max_output_bytes: max,
                grace,
                cwd_capture: None,
                until: Until::OutputCloses,
                sessions: &state.sessions,
            },
            id,
            &tx,
            Some(cancel_rx),
        )
        .await;

        let mut outcome = outcome_from(done);
        outcome.job = Some(id);
        let _ = tx.send(Reply::Outcome(outcome.clone()));
        drop(tx);
        let written = writer.await.unwrap_or_else(|e| Err(e.into()));
        if let Err(e) = written {
            outcome.truncated = true;
            advise(
                &mut outcome,
                format!("part of the output could not be saved: {e}"),
            );
        }
        let _ = done_tx.send(Some(outcome));
    });

    lock(&s.jobs).insert(
        id,
        JobEntry {
            shared,
            cancel: Some(cancel_tx),
            _handle: handle,
        },
    );
    id
}

/// `GET /jobs/{id}` — chunks since `?cursor=`, then a terminal outcome carrying
/// the advanced cursor.
async fn poll(
    State(s): State<Arc<AppState>>,
    UrlPath(id): UrlPath<u64>,
    Query(q): Query<CursorQuery>,
) -> Response {
    let Some(shared) = lookup(&s, id) else {
        return sse_one(no_such_job(id));
    };
    // Before the read: once it's set, everything is in the file.
    let done = shared.done.borrow().clone();
    let mut term = done.unwrap_or(Outcome::default().running(true));
    let cursor = q.cursor.unwrap_or(0);
    let (replies, cursor) = read_job_since(&shared.out_path, cursor)
        .await
        .unwrap_or_else(|e| {
            advise(&mut term, unread(&e));
            (Vec::new(), cursor)
        });
    let term = term.job(id).cursor(cursor);

    let body = stream! {
        for reply in replies {
            if matches!(reply, Reply::Chunk(_)) {
                yield Ok::<Event, Infallible>(reply_event(&reply));
            }
        }
        yield Ok(reply_event(&Reply::Outcome(term)));
    };
    Sse::new(body).into_response()
}

/// `GET /jobs/{id}/wait` — follow the job to completion (or the soft timeout),
/// streaming chunks as they arrive then a terminal outcome.
async fn wait(
    State(s): State<Arc<AppState>>,
    UrlPath(id): UrlPath<u64>,
    Query(q): Query<WaitQuery>,
) -> Response {
    let Some(shared) = lookup(&s, id) else {
        return sse_one(no_such_job(id));
    };
    let mut cursor = q.cursor.unwrap_or(0);
    if q.timeout.is_some_and(|t| t.is_nan() || t < 0.0) {
        let message = "the timeout must be a number of seconds, not negative";
        return (StatusCode::BAD_REQUEST, message).into_response();
    }
    // One too far off to be told is none.
    let deadline = q.timeout.and_then(|t| {
        Instant::now().checked_add(Duration::try_from_secs_f64(t).ok()?)
    });

    let body = stream! {
        loop {
            // Before the read: once it's set, everything is in the file. Set
            // after it, the next pass reads the rest.
            let done = shared.done.borrow().clone();
            let read = read_job_since(&shared.out_path, cursor).await;
            // Tried again on the next pass, and told of if this is the last.
            let error = read.as_ref().err().map(unread);
            let (replies, next) = read.unwrap_or_else(|_| (Vec::new(), cursor));
            cursor = next;
            for reply in replies {
                if matches!(reply, Reply::Chunk(_)) {
                    yield Ok::<Event, Infallible>(reply_event(&reply));
                }
            }
            let is_late = deadline.is_some_and(|d| Instant::now() >= d);
            let term = done.or_else(|| {
                is_late.then(|| Outcome::default().running(true))
            });
            if let Some(term) = term {
                let mut term = term.job(id).cursor(cursor);
                if let Some(error) = error {
                    advise(&mut term, error);
                }
                yield Ok(reply_event(&Reply::Outcome(term)));
                break;
            }
            // No longer than there is to wait.
            let pause = Duration::from_millis(100);
            tokio::time::sleep(deadline.map_or(pause, |d| {
                pause.min(d.saturating_duration_since(Instant::now()))
            }))
            .await;
        }
    };
    Sse::new(body).into_response()
}

/// `POST /jobs/{id}/kill` — signal the job's session and acknowledge.
async fn kill(
    State(s): State<Arc<AppState>>,
    UrlPath(id): UrlPath<u64>,
) -> Json<Outcome> {
    let mut jobs = lock(&s.jobs);
    let Some(job) = jobs.get_mut(&id) else {
        return Json(no_such_job(id));
    };
    // The runner holds the receiver for as long as there is a job to signal.
    let signalled = job.cancel.take().is_some_and(|tx| tx.send(()).is_ok());
    let outcome = match signalled {
        true => Outcome::default(),
        false => failed(
            ErrorKind::NoSuchJob,
            format!("job {id} has already finished or been killed"),
        ),
    };
    Json(outcome.job(id))
}

/// `POST /killall` — signal every live job; returns how many were signalled.
async fn killall(State(s): State<Arc<AppState>>) -> Json<usize> {
    Json(signal_all(&s))
}

/// Take and fire every job's cancel; returns the count signalled.
fn signal_all(s: &Arc<AppState>) -> usize {
    lock(&s.jobs)
        .values_mut()
        .filter_map(|e| e.cancel.take())
        .filter_map(|tx| tx.send(()).ok())
        .count()
}

/// Clone a job's shared handles out from under the registry lock.
fn lookup(s: &Arc<AppState>, id: u64) -> Option<Arc<JobShared>> {
    lock(&s.jobs).get(&id).map(|e| e.shared.clone())
}

/// What the model is told when a job's output could not be read.
fn unread(error: &std::io::Error) -> String {
    format!("the job's output could not be read: {error}")
}

/// Read a job's NDJSON output file from `cursor`, returning the complete
/// [`Reply`] lines and the new cursor (byte offset past the last full line).
async fn read_job_since(
    path: &Path,
    cursor: u64,
) -> std::io::Result<(Vec<Reply>, u64)> {
    let mut f = match tokio::fs::File::open(path).await {
        Ok(f) => f,
        // The job has yet to make it. If it can't, its outcome says so.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), cursor));
        }
        Err(e) => return Err(e),
    };
    f.seek(SeekFrom::Start(cursor)).await?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).await?;
    let mut replies = Vec::new();
    let mut consumed = 0usize;
    for line in buf.split_inclusive(|&b| b == b'\n') {
        let Some(json) = line.strip_suffix(b"\n") else {
            break; // incomplete trailing line — leave it for the next read
        };
        consumed += line.len();
        if let Ok(reply) = serde_json::from_slice::<Reply>(json) {
            replies.push(reply);
        }
    }
    Ok((replies, cursor + consumed as u64))
}

/// Map a [`Reply`] to its SSE [`Event`] (named [`event::CHUNK`]/[`event::OUTCOME`]).
fn reply_event(reply: &Reply) -> Event {
    let (name, data) = match reply {
        Reply::Chunk(c) => (event::CHUNK, serde_json::to_string(c)),
        Reply::Outcome(o) => (event::OUTCOME, serde_json::to_string(o)),
        // Ready never appears on a stream, and there is no other. As an
        // outcome it is one the host can't read, which it says.
        other => (event::OUTCOME, serde_json::to_string(other)),
    };
    Event::default()
        .event(name)
        .data(data.unwrap_or_else(|_| "{}".to_string()))
}

/// An SSE response that emits a single outcome event and closes (background
/// receipts, restart acks, errors).
fn sse_one(outcome: Outcome) -> Response {
    let body = stream! {
        yield Ok::<Event, Infallible>(reply_event(&Reply::Outcome(outcome)));
    };
    Sse::new(body).into_response()
}

/// Compose a terminal [`Outcome`] from a finished [`run_command`].
fn outcome_from(done: crate::session::RunDone) -> Outcome {
    match done.spawn_error {
        Some(error) => Outcome::default().error(error),
        None => Outcome::default()
            .exit(done.exit)
            .timed_out(done.timed_out)
            .truncated(done.truncated)
            .advice(done.left_behind.then(|| {
                "a process this command started is still running; its output \
                 from here on is discarded, unless it is sent to a file"
                    .to_string()
            })),
    }
}

/// The [`Outcome`] of what could not be done.
fn failed(kind: ErrorKind, message: impl Into<String>) -> Outcome {
    Outcome::default().error(ProtocolError::new(kind, message))
}

/// Add `advice` to what `outcome` has already.
fn advise(outcome: &mut Outcome, advice: String) {
    outcome.advice = Some(match outcome.advice.take() {
        Some(first) => format!("{first}; {advice}"),
        None => advice,
    });
}

/// What the model is told when the persisted cwd is `gone`.
fn cwd_reset(gone: &Path, workdir: &Path) -> String {
    format!(
        "the working directory {} no longer exists; the next command starts \
         in {}",
        gone.display(),
        workdir.display()
    )
}

/// A `no_such_job` error outcome.
fn no_such_job(id: u64) -> Outcome {
    failed(ErrorKind::NoSuchJob, format!("no such job: {id}")).job(id)
}

/// `?cursor=` for `poll`.
#[derive(Deserialize)]
struct CursorQuery {
    cursor: Option<u64>,
}

/// `?cursor=&timeout=` for `wait`, whose timeout is in seconds and can have a
/// fraction.
#[derive(Deserialize)]
struct WaitQuery {
    cursor: Option<u64>,
    timeout: Option<f64>,
}

#[cfg(test)]
mod tests {
    use misanthropic::tool::bash::{PROTOCOL_VERSION, Stream};
    use tokio::net::TcpListener;

    use super::*;

    /// Start a (plain-HTTP) server on an ephemeral 127.0.0.1 port; return its
    /// base URL. These exercise the router/handlers directly — the mutual-TLS
    /// serving path has its own end-to-end test in [`crate::tls`].
    async fn start() -> String {
        start_with(config()).await
    }

    fn config() -> ServeConfig {
        ServeConfig {
            shell: PathBuf::from("/bin/bash"),
            workdir: std::env::temp_dir(),
            persist_cwd: false,
            max_output_bytes: 1 << 20,
            grace: Duration::from_secs(2),
        }
    }

    async fn start_with(config: ServeConfig) -> String {
        start_state(Arc::new(AppState::new(config).unwrap())).await
    }

    async fn start_state(state: Arc<AppState>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, router(state)).await.unwrap();
        });
        format!("http://{addr}")
    }

    /// A client for plain-HTTP loopback. With no roots to trust, it builds on
    /// a host with no certificate store too.
    fn http() -> reqwest::Client {
        reqwest::Client::builder()
            .tls_certs_only([])
            .build()
            .unwrap()
    }

    async fn post_run(
        base: &str,
        body: serde_json::Value,
    ) -> reqwest::Response {
        http()
            .post(format!("{base}/run"))
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    /// Run `command` in the foreground: its stdout and [`Outcome`].
    async fn foreground(
        base: &str,
        command: &str,
        timeout_secs: Option<u64>,
    ) -> (String, Outcome) {
        let command = Known::Run {
            command: command.to_string().into(),
            background: None,
            timeout_secs,
        };
        let sse = post_run(base, serde_json::to_value(command).unwrap())
            .await
            .text()
            .await
            .unwrap();
        parse(&sse)
    }

    /// Start `command` as a background job.
    async fn background(base: &str, command: &str) -> u64 {
        let command = Known::Run {
            command: command.to_string().into(),
            background: Some(true),
            timeout_secs: None,
        };
        let receipt = post_run(base, serde_json::to_value(command).unwrap())
            .await
            .text()
            .await
            .unwrap();
        job_id(&receipt).expect("job id")
    }

    async fn wait_job(base: &str, job: u64, secs: u64) -> (String, Outcome) {
        let sse = http()
            .get(format!("{base}/jobs/{job}/wait?timeout={secs}"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        parse(&sse)
    }

    async fn restart(base: &str) {
        let restart = Known::Restart { restart: true };
        let sse = post_run(base, serde_json::to_value(restart).unwrap())
            .await
            .text()
            .await
            .unwrap();
        let (_, outcome) = parse(&sse);
        assert_eq!(outcome.exit, Some(0));
        assert!(outcome.error.is_none());
    }

    async fn kill_job(base: &str, job: u64) -> Outcome {
        http()
            .post(format!("{base}/jobs/{job}/kill"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    /// The stdout and the terminal [`Outcome`] of a whole SSE response.
    fn parse(sse: &str) -> (String, Outcome) {
        let replies = sse
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|data| serde_json::from_str::<Reply>(data.trim()).unwrap());
        let mut stdout = String::new();
        let mut outcome = None;
        for reply in replies {
            match reply {
                Reply::Chunk(chunk)
                    if matches!(chunk.stream, Stream::Stdout) =>
                {
                    stdout.push_str(&chunk.data)
                }
                Reply::Outcome(last) => outcome = Some(last),
                _ => {}
            }
        }
        (stdout, outcome.expect("an outcome"))
    }

    /// Pull the `job` id out of an SSE response's outcome `data:` line.
    fn job_id(sse: &str) -> Option<u64> {
        sse.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Outcome>(d.trim()).ok())
            .find_map(|o| o.job)
    }

    /// A unique sentinel path for "did the killed command keep running?" tests.
    fn sentinel(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "bashd-test-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[tokio::test]
    async fn handshake_reports_protocol() {
        let base = start().await;
        let ready: Ready = http()
            .get(format!("{base}/"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ready.protocol, PROTOCOL_VERSION);
        assert!(!ready.persist_cwd);
    }

    #[tokio::test]
    async fn foreground_streams_output_and_exit() {
        let base = start().await;
        let body =
            post_run(&base, serde_json::json!({"command": "echo hello"}))
                .await
                .text()
                .await
                .unwrap();
        assert!(body.contains("hello"), "{body}");
        assert!(body.contains(event::OUTCOME), "{body}");
        assert!(body.contains("\"exit\":0"), "{body}");
    }

    #[tokio::test]
    async fn foreground_reports_nonzero_exit() {
        let base = start().await;
        let body = post_run(&base, serde_json::json!({"command": "exit 3"}))
            .await
            .text()
            .await
            .unwrap();
        assert!(body.contains("\"exit\":3"), "{body}");
    }

    #[tokio::test]
    async fn background_runs_and_wait_collects() {
        let base = start().await;
        let receipt = post_run(
            &base,
            serde_json::json!({"command": "echo bg", "background": true}),
        )
        .await
        .text()
        .await
        .unwrap();
        let job =
            job_id(&receipt).expect("background receipt carries a job id");

        let waited = http()
            .get(format!("{base}/jobs/{job}/wait?timeout=10"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(waited.contains("bg"), "{waited}");
        assert!(waited.contains("\"exit\":0"), "{waited}");
    }

    #[tokio::test]
    async fn disconnect_reaps_child() {
        let base = start().await;
        let marker = sentinel("disconnect");
        let cmd = format!("sleep 2; echo done > {}", marker.display());

        // Start the request, then drop it without reading the body (disconnect).
        let resp = post_run(&base, serde_json::json!({ "command": cmd })).await;
        drop(resp);

        // Past when the sentinel would have been written had it survived.
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(
            !marker.exists(),
            "disconnect should have reaped the child before it wrote the sentinel"
        );
    }

    #[tokio::test]
    async fn kill_stops_background_job() {
        let base = start().await;
        let marker = sentinel("kill");
        let cmd = format!("sleep 3; echo done > {}", marker.display());
        let receipt = post_run(
            &base,
            serde_json::json!({ "command": cmd, "background": true }),
        )
        .await
        .text()
        .await
        .unwrap();
        let job = job_id(&receipt).expect("job id");

        http()
            .post(format!("{base}/jobs/{job}/kill"))
            .send()
            .await
            .unwrap();

        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(
            !marker.exists(),
            "kill should stop the job before its sentinel"
        );
    }

    /// The bug: the pipes were read to their end with neither the timeout nor
    /// the cancel, so a command that left a process behind never returned.
    #[tokio::test]
    async fn a_process_left_behind_does_not_hold_the_command() {
        let base = start().await;
        let marker = sentinel("left-behind");
        let command = format!(
            "(sleep 3; echo late; echo late > {}; sleep 20) & echo started",
            marker.display()
        );
        let begun = Instant::now();
        let (stdout, outcome) = foreground(&base, &command, None).await;
        assert!(begun.elapsed() < Duration::from_secs(3), "held");
        assert_eq!(stdout, "started\n");
        assert_eq!((outcome.exit, outcome.running), (Some(0), false));
        let advice = outcome.advice.expect("says output is lost from here");
        assert!(advice.contains("still running"), "{advice}");

        // It lives on, and writing to the pipe it holds doesn't kill it.
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(marker.exists(), "the process left behind should live on");
        let _ = std::fs::remove_file(&marker);
    }

    /// The bug: SIGKILL was sent only if the shell itself outlived SIGTERM.
    #[tokio::test]
    async fn a_timeout_kills_what_ignores_sigterm() {
        let base = start().await;
        let marker = sentinel("trap");
        let command = format!(
            "(trap '' TERM; sleep 5; echo done > {}) & wait",
            marker.display()
        );
        let begun = Instant::now();
        let (_, outcome) = foreground(&base, &command, Some(1)).await;
        assert!(begun.elapsed() < Duration::from_secs(5), "held");
        assert!(outcome.timed_out);
        assert_eq!(outcome.advice, None, "nothing is left");
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!marker.exists(), "it outlived the timeout");
    }

    /// The bug: once a job's shell had exited, `kill` said it killed the job
    /// and signalled nothing.
    #[tokio::test]
    async fn kill_reaches_a_job_whose_shell_has_exited() {
        let base = start().await;
        let marker = sentinel("kill-late");
        let command =
            format!("(sleep 4; echo done > {}) & echo up", marker.display());
        let job = background(&base, &command).await;
        let (stdout, outcome) = wait_job(&base, job, 1).await;
        assert_eq!(stdout, "up\n");
        assert!(outcome.running, "its output is still open");

        assert!(kill_job(&base, job).await.error.is_none());
        let (_, outcome) = wait_job(&base, job, 3).await;
        assert!(!outcome.running, "killed");
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!marker.exists(), "it outlived the kill");
    }

    /// The bug: `kill` of a job that had ended claimed success.
    #[tokio::test]
    async fn kill_of_a_finished_job_says_so() {
        let base = start().await;
        let job = background(&base, "true").await;
        assert!(!wait_job(&base, job, 5).await.1.running);
        for _ in 0..2 {
            let error = kill_job(&base, job).await.error.expect("an error");
            assert!(error.message.contains("finished"), "{}", error.message);
        }
    }

    /// The bug: `wait` read the output and then asked if the job was done, so
    /// what it wrote in between was lost.
    #[tokio::test]
    async fn wait_keeps_what_a_job_writes_last() {
        let base = start_with(ServeConfig {
            max_output_bytes: 64 << 20,
            ..config()
        })
        .await;
        let job = background(
            &base,
            "head -c 12000000 /dev/zero | tr '\\0' x; sleep 2; echo THE-END",
        )
        .await;
        // Hold the stream open unread, so `wait` stalls midway through what
        // it read while the job ends.
        let response = http()
            .get(format!("{base}/jobs/{job}/wait"))
            .send()
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        let (stdout, outcome) = parse(&response.text().await.unwrap());
        assert_eq!(outcome.exit, Some(0));
        assert!(stdout.ends_with("THE-END\n"), "{} bytes", stdout.len());
    }

    /// The bug: `poll` read the output and then asked if the job was done, so
    /// what it wrote in between was lost. The job here ends at every point
    /// where `poll` waits for the file, one after the other.
    #[tokio::test]
    async fn poll_keeps_what_a_job_writes_last() {
        let line = |data: &str| {
            let chunk =
                misanthropic::tool::bash::Chunk::new(1, Stream::Stdout, data);
            serde_json::to_string(&Reply::Chunk(chunk)).unwrap() + "\n"
        };
        // More than there are: it waits for each open, seek and read.
        for pauses in 0..12 {
            let state = Arc::new(AppState::new(config()).unwrap());
            let out_path = state.jobs_dir.join("1.ndjson");
            std::fs::write(&out_path, line("first ")).unwrap();
            let (done_tx, done) = watch::channel(None);
            let shared = Arc::new(JobShared {
                out_path: out_path.clone(),
                done,
            });
            let entry = JobEntry {
                shared,
                cancel: None,
                _handle: tokio::spawn(async {}),
            };
            lock(&state.jobs).insert(1, entry);

            let query = Query(CursorQuery { cursor: None });
            let mut looking =
                std::pin::pin!(poll(State(state), UrlPath(1), query));
            let mut context =
                std::task::Context::from_waker(std::task::Waker::noop());
            let mut over = false;
            for _ in 0..pauses {
                if looking.as_mut().poll(&mut context).is_ready() {
                    over = true;
                    break;
                }
                // Long enough for the file operation it waits for.
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if over {
                continue;
            }

            // The job writes its last line, and is done.
            let written = std::fs::read_to_string(&out_path).unwrap();
            std::fs::write(&out_path, written + &line("last")).unwrap();
            done_tx.send(Some(Outcome::default())).unwrap();

            let response = looking.await;
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let (stdout, outcome) = parse(std::str::from_utf8(&body).unwrap());
            if !outcome.running {
                assert_eq!(stdout, "first last", "after {pauses} pauses");
            }
        }
    }

    /// The bug: `restart` stopped the background jobs only. A server that a
    /// foreground command had started ran on, and kept its port.
    #[tokio::test]
    async fn restart_stops_what_commands_left_running() {
        let base = start().await;
        let quiet = sentinel("restart-quiet");
        let loud = sentinel("restart-loud");
        let stubborn = sentinel("restart-stubborn");
        let job = sentinel("restart-job");
        for command in [
            // Its output goes elsewhere, so the command is over at once.
            format!(
                "(sleep 4; touch {}) >/dev/null 2>&1 & echo up",
                quiet.display()
            ),
            format!("(sleep 4; touch {}) & echo up", loud.display()),
            format!(
                "(trap '' TERM; sleep 4; touch {}) >/dev/null 2>&1 & echo up",
                stubborn.display()
            ),
        ] {
            let (stdout, outcome) = foreground(&base, &command, None).await;
            assert_eq!((stdout.as_str(), outcome.exit), ("up\n", Some(0)));
        }
        // A job that is over, but for what it left behind.
        let command = format!(
            "(sleep 4; touch {}) >/dev/null 2>&1 & echo up",
            job.display()
        );
        let id = background(&base, &command).await;
        assert!(!wait_job(&base, id, 5).await.1.running);

        restart(&base).await;

        tokio::time::sleep(Duration::from_secs(5)).await;
        for marker in [quiet, loud, stubborn, job] {
            assert!(!marker.exists(), "{} outlived it", marker.display());
        }
        // The session goes on.
        assert_eq!(foreground(&base, "echo hi", None).await.0, "hi\n");
    }

    /// The bug: `timeout` and the jobs of `set -m` have process groups of
    /// their own, where neither `restart` nor `kill` found them.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn no_group_of_its_own_hides_a_process() {
        let base = start().await;
        let markers = ["timeout", "monitor", "job"]
            .map(|name| sentinel(&format!("own-group-{name}")));
        let [timeout, monitor, job] = markers.each_ref().map(|m| m.display());

        // `timeout` makes a group of its own unless it leads one.
        let command =
            format!("timeout 60 sh -c 'sleep 4; touch {job}'; echo after");
        let id = background(&base, &command).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(kill_job(&base, id).await.error.is_none());

        for command in [
            format!(
                "timeout 60 sh -c 'sleep 4; touch {timeout}' \
                 >/dev/null 2>&1 & echo up"
            ),
            format!(
                "set -m; (sleep 4; touch {monitor}) >/dev/null 2>&1 & echo up"
            ),
        ] {
            assert_eq!(foreground(&base, &command, None).await.0, "up\n");
        }
        restart(&base).await;

        tokio::time::sleep(Duration::from_secs(5)).await;
        for marker in &markers {
            assert!(!marker.exists(), "{} outlived it", marker.display());
        }
    }

    /// The bug: a command that `restart` had stopped stored its directory
    /// after the reset. Something that left its session holds its output here,
    /// so that it is late for sure.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_stopped_command_does_not_undo_the_restart() {
        let home = tempdir("restart-cwd");
        let base = start_with(ServeConfig {
            persist_cwd: true,
            workdir: home.clone(),
            ..config()
        })
        .await;
        let command = Known::Run {
            command: "cd /usr; setsid sleep 3 & sleep 9; true".into(),
            background: None,
            timeout_secs: None,
        };
        let running =
            post_run(&base, serde_json::to_value(command).unwrap()).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(running);
        restart(&base).await;

        tokio::time::sleep(Duration::from_secs(1)).await;
        let (pwd, _) = foreground(&base, "pwd", None).await;
        assert_eq!(pwd, format!("{}\n", home.display()));
        std::fs::remove_dir(home).unwrap();
    }

    /// The bug: a timeout past what the clock can hold was a panic.
    #[tokio::test]
    async fn wait_takes_any_timeout() {
        let base = start().await;
        let job = background(&base, "echo hi").await;
        let (stdout, outcome) = wait_job(&base, job, u64::MAX).await;
        assert_eq!((stdout.as_str(), outcome.exit), ("hi\n", Some(0)));
    }

    /// The bug: output that could not be saved (a full `/tmp`) was dropped
    /// without a word.
    #[tokio::test]
    async fn output_that_cannot_be_saved_is_reported() {
        let state = Arc::new(AppState::new(config()).unwrap());
        std::fs::remove_dir(&state.jobs_dir).unwrap();
        let base = start_state(state).await;
        let job = background(&base, "echo lost").await;
        let (stdout, outcome) = wait_job(&base, job, 5).await;
        assert_eq!((stdout.as_str(), outcome.exit), ("", Some(0)));
        assert!(outcome.truncated);
        let advice = outcome.advice.expect("says why");
        assert!(advice.contains("could not be saved"), "{advice}");
    }

    /// The bug: output that was saved and can't be read was dropped without a
    /// word. (A directory in the file's place opens, and doesn't read.)
    #[tokio::test]
    async fn output_that_cannot_be_read_is_reported() {
        let state = Arc::new(AppState::new(config()).unwrap());
        std::fs::create_dir(state.jobs_dir.join("1.ndjson")).unwrap();
        let base = start_state(state).await;
        let job = background(&base, "echo lost").await;
        let (_, waited) = wait_job(&base, job, 5).await;
        let polled = http().get(format!("{base}/jobs/{job}")).send().await;
        let (_, polled) = parse(&polled.unwrap().text().await.unwrap());
        for outcome in [waited, polled] {
            let advice = outcome.advice.expect("says why");
            assert!(advice.contains("could not be read"), "{advice}");
        }
    }

    /// The bug: a timeout was whole seconds only.
    #[tokio::test]
    async fn wait_takes_a_fraction_of_a_second() {
        let base = start().await;
        let job = background(&base, "sleep 5").await;
        let wait = async |timeout: &str| {
            let url = format!("{base}/jobs/{job}/wait?timeout={timeout}");
            http().get(url).send().await.unwrap()
        };
        let begun = Instant::now();
        let body = wait("0.4").await.text().await.unwrap();
        assert!(parse(&body).1.running);
        let took = begun.elapsed();
        assert!(took >= Duration::from_millis(400), "{took:?}");
        assert!(took < Duration::from_secs(4), "{took:?}");
        for refused in ["-1", "NaN"] {
            assert_eq!(wait(refused).await.status(), 400, "{refused}");
        }
        kill_job(&base, job).await;
    }

    /// The bugs: `exit` skipped the capture of the working directory, and
    /// deleting it left a session no command could start in.
    #[tokio::test]
    async fn a_persisted_cwd_survives_exit_and_its_deletion() {
        let home = tempdir("persist");
        let base = start_with(ServeConfig {
            persist_cwd: true,
            workdir: home.clone(),
            ..config()
        })
        .await;
        let pwd = async || foreground(&base, "pwd", None).await.0;
        let dir = home.join("t1");
        let (home, dir) = (home.display(), dir.display());

        // A trap of the command's own runs, and the exit code is its own.
        let (stdout, outcome) = foreground(
            &base,
            "mkdir t1; cd t1; trap 'echo bye' EXIT; (exit 3)",
            None,
        )
        .await;
        assert_eq!((stdout.as_str(), outcome.exit), ("bye\n", Some(3)));
        assert_eq!(pwd().await, format!("{dir}\n"));
        let (_, outcome) = foreground(&base, "cd ..; exit 4", None).await;
        assert_eq!(outcome.exit, Some(4));
        assert_eq!(pwd().await, format!("{home}\n"));

        // Deleted by the command itself: it is told where the next starts.
        let (_, outcome) = foreground(&base, "cd t1; rm -r ../t1", None).await;
        assert_eq!(outcome.exit, Some(0));
        let advice = outcome.advice.expect("says the directory is gone");
        assert!(advice.contains("no longer exists"), "{advice}");
        assert_eq!(pwd().await, format!("{home}\n"));

        // Deleted by something else since: a command written for one
        // directory doesn't run in another.
        foreground(&base, "mkdir t1; cd t1", None).await;
        std::fs::remove_dir(home.to_string() + "/t1").unwrap();
        let (_, outcome) = foreground(&base, "touch ran", None).await;
        let error = outcome.error.expect("refused");
        assert!(error.message.contains("was not run"), "{}", error.message);
        assert!(!Path::new(&home.to_string()).join("ran").exists());
        assert_eq!(pwd().await, format!("{home}\n"));
        std::fs::remove_dir_all(home.to_string()).unwrap();
    }

    /// A fresh directory, by its real path (as `pwd` prints it).
    fn tempdir(tag: &str) -> PathBuf {
        let dir = sentinel(tag);
        std::fs::create_dir(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    /// What can't be done is an outcome that says why, not a failed request.
    #[tokio::test]
    async fn what_cannot_be_done_says_so() {
        let base = start().await;
        let sse = post_run(&base, serde_json::json!({"dance": true}))
            .await
            .text()
            .await
            .unwrap();
        let error = parse(&sse).1.error.expect("an error");
        assert!(matches!(error.kind, ErrorKind::Unsupported), "{error:?}");

        let outcome = kill_job(&base, 999).await;
        assert_eq!(outcome.job, Some(999));
        let error = outcome.error.expect("an error");
        assert!(matches!(error.kind, ErrorKind::NoSuchJob), "{error:?}");
    }

    #[tokio::test]
    async fn a_command_that_cannot_start_says_so() {
        let mut config = config();
        config.workdir = sentinel("no-such-dir");
        let base = start_with(config).await;
        let (stdout, outcome) = foreground(&base, "echo hello", None).await;
        assert_eq!(stdout, "");
        assert_eq!(outcome.exit, None);
        let error = outcome.error.expect("an error");
        assert!(matches!(error.kind, ErrorKind::Spawn), "{error:?}");
        assert!(error.message.contains("no-such-dir"), "{error:?}");
    }
}
