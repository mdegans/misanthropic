//! Client-side execution of the [bash tool] ([`ServerMethodDef::Bash`]).
//!
//! The bash tool is *predefined* (you add it by versioned name via
//! [`Bash::latest`]) but *client-executed*: the model emits an ordinary [`Use`]
//! (`name: "bash"`) whose [`input`](Use::input) is a
//! [`Command`](crate::tool::bash::Command), and *you* run it — in a **sandbox**,
//! not a filesystem jail. The sandbox runs a tiny **`bashd`** daemon inside the
//! container, which streams output, enforces timeouts, runs background jobs and
//! serves the HTTP/SSE protocol in this module, reached over a published
//! `127.0.0.1` port.
//!
//! Each command gets a fresh login shell (`bash -lc`). Files persist from one
//! command to the next (`~/.profile` and `~/.bashrc` among them); variables,
//! functions and shell options don't, and the working directory only if the
//! sandbox is set to keep it ([`Ready::persist_cwd`]).
//!
//! [`Ready::persist_cwd`]: crate::tool::bash::Ready::persist_cwd
//!
//! This module is sandbox-agnostic: it provides the typed
//! [`Command`](crate::tool::bash::Command) vocabulary,
//! the wire protocol the daemon and host share, the
//! [`BashSandbox`](crate::tool::bash::BashSandbox) trait, and
//! the [`BashTool`](crate::tool::bash::BashTool) adapter that drops into a
//! [`ToolBox`](crate::tool::ToolBox). Enable
//! `bash-container` for the reference `DockerSandbox` executor.
//!
//! For a richer surface, [`RichBash`](crate::tool::bash::RichBash) re-expresses
//! the same sandbox as a *typed, multi-method* tool
//! (`run`/`restart`/`check_output`/`kill`) with background-job completion
//! callbacks.
//!
//! Like [`memory`](crate::tool::memory)/[`text_editor`](crate::tool::text_editor), it
//! *defines* like a server tool and *executes* like a custom one.
//!
//! [bash tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/bash-tool>
//! [`ServerMethodDef::Bash`]: crate::tool::ServerMethodDef::Bash
//! [`Bash::latest`]: crate::tool::Bash::latest
//! [`Use`]: crate::tool::Use

use std::borrow::Cow;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::{MethodDef, Tool, Use};

/// The reference [`BashSandbox`] backed by a Docker/Podman container (the
/// `bash-container` feature).
#[cfg(all(feature = "bash-container", not(target_arch = "wasm32")))]
pub mod docker;
#[cfg(all(feature = "bash-container", not(target_arch = "wasm32")))]
pub use docker::{DockerSandbox, HomeFs, Network, UnknownHomeFs};
/// Re-exported for [`DockerSandbox::home_id`].
#[cfg(all(feature = "bash-container", not(target_arch = "wasm32")))]
pub use uuid::Uuid;

/// Ephemeral per-container PKI for the [`DockerSandbox`] ↔ `bashd` mTLS channel.
#[cfg(all(feature = "bash-container", not(target_arch = "wasm32")))]
mod pki;

/// [`RichBash`] — the bash tool as a typed, multi-method tool (the `#[tool]`
/// macro) with background-completion callbacks. Needs `derive` (the macro) and
/// `tokio` (the watcher's `spawn`).
#[cfg(all(feature = "derive", feature = "tokio"))]
pub mod rich;
#[cfg(all(feature = "derive", feature = "tokio"))]
pub use rich::RichBash;

/// The `bashd` wire-protocol version. Bumped on a breaking change; the host
/// refuses a daemon whose [`Ready::protocol`] does not match.
pub const PROTOCOL_VERSION: u32 = 1;

/// A typed bash command, deserialized from a bash [`Use`]'s [`input`](Use::input)
/// — and the JSON body the host `POST`s to `bashd`'s `/run`.
///
/// A known/unknown union (à la [`model::Model`]/[`Caller`]): commands this crate
/// types land in [`Known`]; anything else round-trips through
/// [`Other`](Command::Other) rather than failing to deserialize a live
/// response.
///
/// [`model::Model`]: crate::model::Model
/// [`Caller`]: crate::tool::Caller
#[derive(
    Clone, Debug, Deserialize, Serialize, JsonSchema, derive_more::From,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
pub enum Command {
    /// A command with typed support.
    #[from]
    Known(Known),
    /// An unrecognized command, kept verbatim so it round-trips.
    Other {
        /// The raw fields of the command.
        #[serde(flatten)]
        rest: serde_json::Map<String, serde_json::Value>,
    },
}

/// The bash commands this crate models. **Untagged**, disambiguated by a
/// distinct required key per variant: only [`Run`](Known::Run) carries
/// `command`, so a `{"restart": …}` / `{"poll": …}` / `{"kill": …}` payload
/// falls through to its arm. The single-key variants are declared *first* so a
/// `Run` never shadows them.
///
/// The predefined `bash_20250124` schema ([`Bash::latest`]) only ever elicits
/// `Run`/`Restart`; the typed [`RichBash`] tool additionally drives
/// `background`/`timeout_secs` and `Poll`/`Kill` (its per-method args map onto
/// these same wire variants).
///
/// [`Bash::latest`]: crate::tool::Bash::latest
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
#[non_exhaustive]
pub enum Known {
    /// Reset the session: stop its background jobs and whatever else its
    /// commands left running (but for what a command put in a session of its
    /// own with `setsid`), and return to the default working directory.
    /// `{"restart": true}`; a `false` is no restart, and leaves the
    /// `command` beside it to [`Run`](Known::Run).
    Restart {
        /// Always `true`; restart the bash session.
        #[serde(deserialize_with = "only_true")]
        restart: bool,
    },
    /// Check on a background job started with `background: true`, returning
    /// its new output since the last check and whether it is still running.
    /// `{"poll": <job id>}`.
    Poll {
        /// The job id to poll.
        poll: u64,
    },
    /// Stop a background job. `{"kill": <job id>}`.
    Kill {
        /// The job id to kill.
        kill: u64,
    },
    /// Run a shell command.
    Run {
        /// The shell command to run.
        command: Cow<'static, str>,
        /// Run detached and return a job id immediately instead of blocking;
        /// poll it with `poll` and stop it with `kill`. (Rich def only.)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background: Option<bool>,
        /// Kill the command (and report a timeout) if it runs longer than this
        /// many seconds. 0 is no limit, as is leaving it out. (Rich def only.)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
}

/// Refuses `false`, which asks for no restart.
fn only_true<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match bool::deserialize(deserializer)? {
        true => Ok(true),
        false => Err(serde::de::Error::custom("`restart` is only ever true")),
    }
}

impl TryFrom<serde_json::Value> for Command {
    type Error = serde_json::Error;

    fn try_from(value: serde_json::Value) -> Result<Self, Self::Error> {
        serde_json::from_value(value)
    }
}

// ---------------------------------------------------------------------------
// `bashd` reply framing — *our* protocol, not Anthropic's. It is `bashd`'s
// internal reply representation, mapped onto SSE events (see [`event`]) and
// background-job files. Designed clean, round-trip tested.
// ---------------------------------------------------------------------------

/// `bashd`'s reply representation: zero or more [`Chunk`](Reply::Chunk)s of
/// streamed output (tagged by [`Stream`]) followed by exactly one terminal
/// [`Outcome`](Reply::Outcome). [`Ready`](Reply::Ready) is the (bare) `GET /`
/// handshake.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
#[non_exhaustive]
pub enum Reply {
    /// The startup handshake (no request id). Disambiguated by its `ready` key.
    Ready {
        /// Handshake payload.
        ready: Ready,
    },
    /// A chunk of streamed output for a running command. Disambiguated by its
    /// `stream`/`data` keys.
    Chunk(Chunk),
    /// The terminal result of a command (exit status, flags). Disambiguated by
    /// its `id` + outcome keys.
    Outcome(Outcome),
}

/// The `bashd` startup handshake — the first [`Reply`] line.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Ready {
    /// The daemon's [`PROTOCOL_VERSION`]; the host refuses a mismatch.
    pub protocol: u32,
    /// The daemon's own version string (`CARGO_PKG_VERSION`).
    pub bashd: Cow<'static, str>,
    /// The shell the daemon drives, e.g. `/bin/bash`.
    pub shell: String,
    /// Whether the daemon persists the working directory across commands.
    pub persist_cwd: bool,
}

impl Ready {
    /// The handshake of a daemon or sandbox that speaks this
    /// [`PROTOCOL_VERSION`]: its own version, the shell it drives, and whether
    /// it keeps the working directory from one command to the next.
    pub fn new(
        bashd: impl Into<Cow<'static, str>>,
        shell: impl Into<String>,
        persist_cwd: bool,
    ) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            bashd: bashd.into(),
            shell: shell.into(),
            persist_cwd,
        }
    }
}

/// Which stream a [`Chunk`] of output came from.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq, Eq))]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}

/// A chunk of a command's streamed output.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Chunk {
    /// The `Request::id` this output belongs to.
    pub id: u64,
    /// Which stream produced it (tagged at the source — the host merges for the
    /// model if it likes).
    pub stream: Stream,
    /// The (UTF-8, lossy) output bytes.
    pub data: String,
}

impl Chunk {
    /// Output `data` of request `id`, from `stream`.
    pub fn new(id: u64, stream: Stream, data: impl Into<String>) -> Self {
        Self {
            id,
            stream,
            data: data.into(),
        }
    }
}

/// A setter per field, for who makes one: a daemon, a [`BashSandbox`], a test.
macro_rules! setters {
    ($of:ident { $($field:ident: $type:ty),* $(,)? }) => {
        impl $of {
            $(
                #[doc = concat!(
                    "Set [`", stringify!($field),
                    "`](Self#structfield.", stringify!($field), ")."
                )]
                pub fn $field(mut self, $field: impl Into<$type>) -> Self {
                    self.$field = $field.into();
                    self
                }
            )*
        }
    };
}

/// The terminal result of a `Request`. Make one from the [`Default`], of no
/// job and with nothing set, and its setters.
///
/// ```
/// use misanthropic::tool::bash::Outcome;
///
/// let outcome = Outcome::default().job(7).running(true);
/// assert_eq!(outcome.job, Some(7));
/// ```
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Outcome {
    /// The `Request::id` this is the outcome of.
    pub id: u64,
    /// The command's exit code, or `None` while a backgrounded job still runs.
    /// 128 plus the signal's number if one killed it, as shells report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// Whether the command is still running (a backgrounded job).
    pub running: bool,
    /// Whether the command was killed for exceeding its `timeout_secs`.
    pub timed_out: bool,
    /// Whether output was truncated at the daemon's hard byte cap.
    pub truncated: bool,
    /// The job id, for backgrounded commands / `poll` / `kill`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<u64>,
    /// Model-facing steering, e.g. a hint not to busy-loop a `poll`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
    /// On a `poll` response (`GET /jobs/{id}`): the new read cursor (byte offset
    /// into the job's output) the host should send on its next poll. `None`
    /// outside of poll responses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u64>,
    /// An op-level failure (e.g. an unsupported command), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
}

setters!(Outcome {
    id: u64,
    exit: Option<i32>,
    running: bool,
    timed_out: bool,
    truncated: bool,
    job: Option<u64>,
    advice: Option<String>,
    cursor: Option<u64>,
    error: Option<ProtocolError>,
});

/// A `bashd` op-level failure, carried on an [`Outcome`].
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct ProtocolError {
    /// The kind of failure.
    pub kind: ErrorKind,
    /// A human/model-readable message.
    pub message: String,
}

impl ProtocolError {
    /// A failure of this kind, and what to say of it.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// The kind of a [`ProtocolError`]. A known/unknown union so a newer daemon's
/// error kind round-trips instead of failing to deserialize.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq, Eq))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorKind {
    /// The requested operation is not implemented by this daemon yet (e.g.
    /// `background`/`poll`/`kill` in the Phase-1 daemon).
    Unsupported,
    /// No such background job for a `poll`/`kill`.
    NoSuchJob,
    /// The command could not be spawned.
    Spawn,
    /// Anything else, including kinds a newer daemon introduced.
    #[serde(other)]
    Other,
}

// ---------------------------------------------------------------------------
// HTTP/SSE transport (host <-> bashd). bashd serves these over a TCP port the
// host reaches via a published `127.0.0.1` mapping (see [`docker`]). Still *our*
// protocol — designed clean, round-trip tested.
//
// - `GET /`               → a bare [`Ready`] (no [`Reply`] wrapper): the
//                           readiness/handshake the host polls with backoff.
// - `POST /run` (Command) → an SSE stream: [`event::CHUNK`] events carrying a
//                           [`Chunk`], then a terminal [`event::OUTCOME`]
//                           carrying an [`Outcome`]. A backgrounded run instead
//                           emits a single [`event::OUTCOME`] (`running: true`,
//                           `job` set) and closes.
// - `GET /jobs/{id}`      → a `poll`: the buffered output since `?cursor=` then
//                           an [`Outcome`] whose [`cursor`](Outcome::cursor)
//                           advances the host's read position.
// - `GET /jobs/{id}/wait` → like a poll, but the stream *follows* the job to
//                           completion (soft `?timeout=` → terminal
//                           `running: true`).
// - `POST /jobs/{id}/kill`→ signal the job's session (TERM→grace→KILL).
// ---------------------------------------------------------------------------

/// SSE `event:` names on the streaming endpoints. The host matches on these to
/// decode each event's `data` as a [`Chunk`] or an [`Outcome`].
pub mod event {
    /// A [`Chunk`](super::Chunk) of streamed output.
    pub const CHUNK: &str = "chunk";
    /// The terminal [`Outcome`](super::Outcome).
    pub const OUTCOME: &str = "outcome";
}

/// The mutual-TLS material `bashd` reads from **stdin** at startup — never argv,
/// env, or disk. The host (`DockerSandbox`) generates an ephemeral per-container
/// PKI, feeds this server half over the launch pipe (then closes it), and keeps
/// the matching client identity to itself. Serialized as one JSON object.
///
/// Stdin is the deliberate channel: argv shows in `ps`/`docker inspect`, and env
/// is logged *and* inherited by the very shell commands `bashd` runs as its
/// children — either would hand the sandboxed payload the keys. The client
/// private key never appears here, only the server identity and the CA public
/// cert `bashd` checks the host's client cert against, so reading this grants at
/// most the ability to *impersonate* `bashd`, never to drive it. Zeroized on
/// drop on both ends.
#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct TlsServerMaterial {
    /// PEM: the server leaf certificate followed by the issuing CA — the chain
    /// `bashd` presents to the host.
    pub cert_chain_pem: String,
    /// PEM: the server leaf's PKCS#8 private key.
    pub key_pem: String,
    /// PEM: the CA certificate `bashd` verifies the host's client cert against.
    pub ca_pem: String,
}

// ---------------------------------------------------------------------------
// Host-side abstraction: the sandbox trait, the aggregated result, the tool.
// ---------------------------------------------------------------------------

/// A host-side aggregate of one command's result: streamed [`Chunk`]s merged
/// into `stdout`/`stderr` plus the terminal [`Outcome`]'s flags. This is what a
/// [`BashSandbox`] hands back; [`BashTool`] renders it for the model.
///
/// Make one from the [`Default`], which is empty, and its setters:
///
/// ```
/// use misanthropic::tool::bash::ExecResult;
///
/// let result = ExecResult::default().stdout("No such file\n").exit(2);
/// assert_eq!(result.render(), "No such file\n(exit code: 2)");
/// ```
#[derive(Clone, Debug, Default)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct ExecResult {
    /// Merged standard output.
    pub stdout: String,
    /// Merged standard error.
    pub stderr: String,
    /// Exit code, or `None` while a backgrounded job still runs. 128 plus the
    /// signal's number if one killed it, as shells report it (137: killed, as
    /// when out of memory).
    pub exit: Option<i32>,
    /// Whether the command is still running.
    pub running: bool,
    /// Whether the command timed out.
    pub timed_out: bool,
    /// Whether output was truncated at the daemon's cap.
    pub truncated: bool,
    /// The job id, for backgrounded commands.
    pub job: Option<u64>,
    /// Model-facing steering from the daemon.
    pub advice: Option<String>,
    /// On a `poll`/`wait` result: the read cursor to send on the next poll
    /// (host bookkeeping — not rendered to the model).
    pub cursor: Option<u64>,
}

setters!(ExecResult {
    stdout: String,
    stderr: String,
    exit: Option<i32>,
    running: bool,
    timed_out: bool,
    truncated: bool,
    job: Option<u64>,
    advice: Option<String>,
    cursor: Option<u64>,
});

impl ExecResult {
    /// Render this result as the single model-facing string a bash `tool_use`
    /// expects: stdout, then stderr, then any truncation/timeout/exit/advice
    /// notes. A [`running`](Self::running) one is the receipt of a background
    /// job just started; for a look at one, by [`poll`](BashSandbox::poll) or
    /// [`wait`](BashSandbox::wait), see [`render_poll`].
    ///
    /// Nothing is cut here: the model gets all the sandbox returned, which from
    /// a `DockerSandbox` can be 10 MiB.
    ///
    /// [`render_poll`]: Self::render_poll
    pub fn render(&self) -> String {
        let mut out = self.output();
        match self.job {
            Some(job) if self.running => {
                push_note(&mut out, &format!("started background job {job}"));
            }
            Some(job) => push_note(&mut out, &self.ending(job)),
            None => {
                if self.timed_out {
                    push_note(&mut out, "command timed out");
                }
                if let Some(code) = self.exit.filter(|code| *code != 0) {
                    push_note(&mut out, &format!("exit code: {code}"));
                }
            }
        }
        self.push_advice(&mut out);
        out
    }

    /// Render a look at background job `job` ([`BashSandbox::poll`] or
    /// [`BashSandbox::wait`]): the new output, then whether the job is still
    /// running or how it ended.
    pub fn render_poll(&self, job: u64) -> String {
        let mut out = self.output();
        let status = match self.running {
            true => format!("background job {job} is still running"),
            false => self.ending(job),
        };
        push_note(&mut out, &status);
        self.push_advice(&mut out);
        out
    }

    /// Stdout, then stderr, then a note if the sandbox cut them.
    fn output(&self) -> String {
        let mut out = self.stdout.clone();
        if !self.stderr.is_empty() {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&self.stderr);
        }
        if self.truncated {
            push_note(&mut out, TRUNCATED);
        }
        out
    }

    /// How background job `job`, no longer running, ended.
    fn ending(&self, job: u64) -> String {
        let how = match self.timed_out {
            true => "timed out and was killed",
            false => "finished",
        };
        match self.exit {
            Some(code) => format!("background job {job} {how} (exit {code})"),
            None => format!("background job {job} {how}"),
        }
    }

    fn push_advice(&self, out: &mut String) {
        if let Some(advice) = &self.advice {
            push_note(out, advice);
        }
    }
}

/// What the model is told when the daemon's cap cut the output.
const TRUNCATED: &str = "output was cut at the size limit and the rest is \
                         lost; to read all of it, send it to a file and read \
                         that in parts";

/// Append a parenthesized note on its own line.
fn push_note(out: &mut String, note: &str) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('(');
    out.push_str(note);
    out.push(')');
}

/// Why a bash sandbox operation failed (host-side). [`BashTool`] turns these
/// into an error [`tool::Result`](crate::tool::Result) for the model.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BashError {
    /// An I/O error talking to the sandbox or daemon.
    #[error("bash sandbox I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The `bashd` handshake failed (version mismatch, no `Ready`, …).
    #[error("bashd handshake failed: {0}")]
    Handshake(String),
    /// The daemon returned a malformed or unexpected protocol message.
    #[error("bashd protocol error: {0}")]
    Protocol(String),
    /// A command was issued before the sandbox was [`start`](BashSandbox::start)ed.
    #[error("bash sandbox not started")]
    NotStarted,
    /// A backend-specific failure (e.g. a `docker` invocation).
    #[error("{0}")]
    Backend(String),
}

/// A place to run bash commands: a session backed by some sandbox
/// (the reference one is `DockerSandbox`, behind `bash-container`).
///
/// The lifecycle methods are where **host-side** concerns live. A sandbox that
/// backs up its home restores it in [`start`](Self::start) and snapshots it in
/// [`teardown`](Self::teardown), where a daemon crash can't lose it.
/// `DockerSandbox` makes no backup; its `home_id` keeps the home in a volume.
#[async_trait::async_trait]
pub trait BashSandbox: Send {
    /// Provision/launch the sandbox, start `bashd`, restore a home backup if
    /// the sandbox keeps one, and complete the [`Ready`] handshake.
    async fn start(&mut self) -> Result<Ready, BashError>;

    /// Run one [`Command`] in the session, returning the aggregated result. A
    /// `Run` with `background: true` returns immediately with the job id set on
    /// [`ExecResult::job`]. Any other is over when its shell exits: a process
    /// it leaves behind (`server &`) lives on, and [`ExecResult::advice`] says
    /// so if its output is lost.
    async fn exec(&mut self, command: Command)
    -> Result<ExecResult, BashError>;

    /// Poll a background job: new output since the host's cursor, plus
    /// running/exit status.
    async fn poll(&mut self, job: u64) -> Result<ExecResult, BashError>;

    /// Block until a background job finishes (or the soft `timeout` elapses,
    /// after which it returns with `running: true`). The output is what is new
    /// since the host's cursor, as for [`poll`](Self::poll).
    async fn wait(
        &mut self,
        job: u64,
        timeout: Option<Duration>,
    ) -> Result<ExecResult, BashError>;

    /// Signal a background job, with all it started but what it put in a
    /// session of its own with `setsid` (TERM→grace→KILL). An error if
    /// the job has already ended, as nothing was signalled.
    async fn kill(&mut self, job: u64) -> Result<(), BashError>;

    /// Reset the session: what its commands left running stops, and the
    /// working directory is the default one. Files stay, unless the sandbox
    /// chooses to start with a clean home (`DockerSandbox` doesn't).
    async fn restart(&mut self) -> Result<(), BashError>;

    /// Tear the sandbox down, after a snapshot of the home if it keeps a
    /// backup. Runs host-side, so it happens regardless of the daemon's state.
    async fn teardown(&mut self) -> Result<(), BashError>;

    /// A future that resolves when background `job` finishes, over an
    /// **independent** connection — so a completion-watcher can await it without
    /// holding a `&mut self` borrow. This is what turns a backgrounded job into
    /// a *push*: [`RichBash`] spawns the returned future and sends the result
    /// through its [`Mailbox`](crate::tool::Mailbox) when it completes. `None`
    /// (the default) means the sandbox can't watch out-of-band, so its
    /// background jobs stay `check_output`-only.
    fn watch(
        &self,
        _job: u64,
    ) -> Option<
        futures::future::BoxFuture<'static, Result<ExecResult, BashError>>,
    > {
        None
    }
}

/// The [`Tool`] adapter: wraps a [`BashSandbox`] and drives it from the
/// conversation. `on_init` → [`start`](BashSandbox::start), `on_teardown` →
/// [`teardown`](BashSandbox::teardown), and each bash `tool_use` →
/// [`exec`](BashSandbox::exec) (or [`restart`](BashSandbox::restart)).
///
/// Drop it into a [`ToolBox`](super::ToolBox) like any other tool: it contributes
/// the predefined [`Bash`](crate::tool::Bash) def (routed by the bare wire name
/// `"bash"`) and dispatches the resulting `tool_use` back to itself.
///
/// That def takes no description, and models know the tool as one shell that
/// lives on from command to command. So `on_init` adds a line to the system
/// prompt that says what persists here: files, and the working directory only
/// with [`Ready::persist_cwd`].
pub struct BashTool<S: BashSandbox> {
    sandbox: S,
    def: MethodDef,
}

impl<S: BashSandbox> BashTool<S> {
    /// A bash tool over `sandbox`, advertising the predefined `bash_20250124`
    /// def ([`Bash::latest`](crate::tool::Bash::latest)).
    pub fn new(sandbox: S) -> Self {
        Self {
            sandbox,
            def: crate::tool::Bash::latest().into(),
        }
    }

    /// The wrapped sandbox.
    pub fn sandbox(&self) -> &S {
        &self.sandbox
    }
}

/// What [`BashTool`] tells the model about shell state, without
/// [`Ready::persist_cwd`] and with it.
const STATE_NOTES: [&str; 2] = [
    "Each `bash` command runs in a fresh shell. Shell state (variables, \
     functions and the working directory) doesn't persist between commands, \
     so keep state in files.",
    "Each `bash` command runs in a fresh shell. Shell state (variables and \
     functions, but not the working directory) doesn't persist between \
     commands, so keep state in files.",
];

/// Have `prompt`'s system prompt say, once, what persists. A resumed prompt
/// has the line already: left as it is, unless the sandbox now differs.
fn note_state(prompt: &mut crate::Prompt, persist_cwd: bool) {
    use crate::prompt::message::{Block, Content};

    let [no_cwd, cwd] = STATE_NOTES;
    let (note, other) = match persist_cwd {
        true => (cwd, no_cwd),
        false => (no_cwd, cwd),
    };
    let system = prompt.system.get_or_insert_with(|| Content(vec![]));
    let said = system.iter_mut().find_map(|block| match block {
        Block::Text { text, .. } if **text == *note || **text == *other => {
            Some(text)
        }
        _ => None,
    });
    match said {
        Some(text) if **text == *note => {}
        Some(text) => *text = note.into(),
        None => {
            system.push(note);
        }
    }
}

#[async_trait::async_trait]
impl<S: BashSandbox> Tool for BashTool<S> {
    fn name(&self) -> &str {
        "bash"
    }

    fn definitions(&self) -> Vec<MethodDef> {
        vec![self.def.clone()]
    }

    async fn on_init(
        &mut self,
        prompt: &mut crate::Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let ready = self.sandbox.start().await?;
        note_state(prompt, ready.persist_cwd);
        Ok(())
    }

    async fn on_teardown(
        &mut self,
        _prompt: &mut crate::Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.sandbox.teardown().await?;
        Ok(())
    }

    async fn call(&mut self, call: Use) -> crate::tool::Result {
        let id = call.id;
        let command = match Command::try_from(call.input) {
            Ok(command) => command,
            Err(e) => {
                return crate::tool::Result::new(
                    id,
                    format!("Error: could not parse bash command: {e}"),
                )
                .error();
            }
        };

        match command {
            // `restart` routes to the sandbox layer (it may drop a borked
            // home), not into the daemon as a command.
            Command::Known(Known::Restart { .. }) => {
                match self.sandbox.restart().await {
                    Ok(()) => {
                        crate::tool::Result::new(id, "bash session restarted")
                    }
                    Err(e) => {
                        crate::tool::Result::new(id, e.to_string()).error()
                    }
                }
            }
            // `poll`/`kill` address a background job by id, via their own
            // endpoints rather than the run stream.
            Command::Known(Known::Poll { poll }) => {
                let polled = self.sandbox.poll(poll).await;
                render(id, polled, |result| result.render_poll(poll))
            }
            Command::Known(Known::Kill { kill }) => {
                match self.sandbox.kill(kill).await {
                    Ok(()) => crate::tool::Result::new(
                        id,
                        format!("killed background job {kill}"),
                    ),
                    Err(e) => {
                        crate::tool::Result::new(id, e.to_string()).error()
                    }
                }
            }
            // `Run` (foreground or background) and anything unknown go to the
            // run endpoint.
            other => {
                let result = self.sandbox.exec(other).await;
                render(id, result, ExecResult::render)
            }
        }
    }
}

/// Turn an [`ExecResult`] (rendered `with`) or error into a model-facing
/// [`tool::Result`](crate::tool::Result); a timeout is surfaced as an error.
fn render(
    id: Cow<'static, str>,
    result: std::result::Result<ExecResult, BashError>,
    with: impl FnOnce(&ExecResult) -> String,
) -> crate::tool::Result {
    match result {
        Ok(result) => {
            let reply = crate::tool::Result::new(id, with(&result));
            if result.timed_out {
                reply.error()
            } else {
                reply
            }
        }
        Err(e) => crate::tool::Result::new(id, e.to_string()).error(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_known_variants_roundtrip() {
        for (raw, want_run, want_restart) in [
            (r#"{"command":"ls -la"}"#, true, false),
            (r#"{"command":"sleep 1","background":true}"#, true, false),
            (r#"{"command":"make","timeout_secs":30}"#, true, false),
            (r#"{"restart":true}"#, false, true),
        ] {
            let cmd: Command = serde_json::from_str(raw).unwrap();
            assert!(matches!(cmd, Command::Known(_)), "{raw}");
            if want_run {
                assert!(
                    matches!(cmd, Command::Known(Known::Run { .. })),
                    "expected Run for {raw}"
                );
            }
            if want_restart {
                assert!(
                    matches!(cmd, Command::Known(Known::Restart { .. })),
                    "expected Restart for {raw}"
                );
            }
        }
    }

    #[test]
    fn poll_and_kill_carry_job_ids() {
        let poll: Command = serde_json::from_str(r#"{"poll":7}"#).unwrap();
        assert!(matches!(poll, Command::Known(Known::Poll { poll: 7 })));
        let kill: Command = serde_json::from_str(r#"{"kill":7}"#).unwrap();
        assert!(matches!(kill, Command::Known(Known::Kill { kill: 7 })));
    }

    /// A `Run` with an unrelated stray key still parses as `Run` (the unique
    /// single-key variants come first, but they require *their* key, so a plain
    /// `command` with extra noise stays a `Run`).
    #[test]
    fn run_with_stray_key_stays_run() {
        let cmd: Command =
            serde_json::from_str(r#"{"command":"ls","unrelated":1}"#).unwrap();
        assert!(matches!(cmd, Command::Known(Known::Run { .. })));
    }

    /// Both of the predefined tool's parameters, filled in: `false` asks for
    /// no restart.
    #[test]
    fn restart_false_runs_the_command() {
        let parse = |raw| serde_json::from_str::<Command>(raw).unwrap();
        let run = parse(r#"{"command":"ls","restart":false}"#);
        assert!(
            matches!(&run, Command::Known(Known::Run { command, .. })
                if command == "ls"),
            "{run:?}"
        );
        let nothing = parse(r#"{"restart":false}"#);
        assert!(matches!(nothing, Command::Other { .. }), "{nothing:?}");
    }

    #[test]
    fn command_roundtrips_byte_equal() {
        for raw in [
            r#"{"command":"ls -la"}"#,
            r#"{"restart":true}"#,
            r#"{"poll":3}"#,
            r#"{"kill":3}"#,
        ] {
            let cmd: Command = serde_json::from_str(raw).unwrap();
            assert_eq!(serde_json::to_string(&cmd).unwrap(), raw, "{raw}");
        }
    }

    #[test]
    fn reply_variants_discriminate() {
        let ready: Reply = serde_json::from_str(
            r#"{"ready":{"protocol":1,"bashd":"0.1.0","shell":"/bin/bash","persist_cwd":false}}"#,
        )
        .unwrap();
        assert!(matches!(ready, Reply::Ready { .. }));

        let chunk: Reply =
            serde_json::from_str(r#"{"id":1,"stream":"stdout","data":"hi\n"}"#)
                .unwrap();
        assert!(matches!(chunk, Reply::Chunk(_)));

        let outcome: Reply = serde_json::from_str(
            r#"{"id":1,"running":false,"timed_out":false,"truncated":false,"exit":0}"#,
        )
        .unwrap();
        assert!(matches!(outcome, Reply::Outcome(_)));
    }

    #[test]
    fn ready_handshake_roundtrips_bare() {
        // `GET /` returns a bare `Ready`, not wrapped in a `Reply`.
        let ready: Ready = crate::utils::roundtrip(
            r#"{"protocol":1,"bashd":"0.1.0","shell":"/bin/bash","persist_cwd":false}"#,
        );
        assert_eq!(ready.protocol, PROTOCOL_VERSION);
        assert!(!ready.persist_cwd);
    }

    #[test]
    fn outcome_carries_poll_cursor() {
        let o: Outcome = crate::utils::roundtrip(
            r#"{"id":0,"running":true,"timed_out":false,"truncated":false,"job":7,"cursor":4096}"#,
        );
        assert_eq!(o.job, Some(7));
        assert_eq!(o.cursor, Some(4096));
        assert!(o.running);
    }

    #[test]
    fn outcome_without_cursor_omits_it() {
        // Back-compat: an Outcome with no cursor round-trips unchanged.
        let o: Outcome = crate::utils::roundtrip(
            r#"{"id":1,"running":false,"timed_out":false,"truncated":false,"exit":0}"#,
        );
        assert_eq!(o.cursor, None);
    }

    #[test]
    fn sse_event_names() {
        assert_eq!(event::CHUNK, "chunk");
        assert_eq!(event::OUTCOME, "outcome");
    }

    #[test]
    fn tls_material_roundtrips() {
        let json = serde_json::to_string(&TlsServerMaterial {
            cert_chain_pem: "CERT\nCA".into(),
            key_pem: "KEY".into(),
            ca_pem: "CA".into(),
        })
        .unwrap();
        let back: TlsServerMaterial = serde_json::from_str(&json).unwrap();
        assert_eq!(back.cert_chain_pem, "CERT\nCA");
        assert_eq!(back.key_pem, "KEY");
        assert_eq!(back.ca_pem, "CA");
    }

    #[test]
    fn unsupported_error_kind_roundtrips() {
        let err: ProtocolError = serde_json::from_str(
            r#"{"kind":"unsupported","message":"poll not yet supported"}"#,
        )
        .unwrap();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        // An unknown kind from a newer daemon falls into `Other`, not an error.
        let future: ProtocolError =
            serde_json::from_str(r#"{"kind":"from_the_future","message":"x"}"#)
                .unwrap();
        assert_eq!(future.kind, ErrorKind::Other);
    }

    #[test]
    fn exec_result_render_merges_and_notes() {
        let r = ExecResult {
            stdout: "out".into(),
            stderr: "err".into(),
            exit: Some(2),
            ..Default::default()
        };
        let s = r.render();
        assert!(s.contains("out"));
        assert!(s.contains("err"));
        assert!(s.contains("exit code: 2"));
    }

    #[test]
    fn exec_result_render_says_what_was_cut() {
        let cut = ExecResult {
            stdout: "partial".into(),
            exit: Some(0),
            truncated: true,
            ..Default::default()
        };
        assert_eq!(cut.render(), format!("partial\n({TRUNCATED})"));
        assert!(cut.render_poll(7).contains(TRUNCATED));
    }

    /// Starting a job, looking at one that runs, and at one that ended.
    #[test]
    fn exec_result_render_tells_job_states_apart() {
        let job = |running, exit, timed_out| ExecResult {
            stdout: "x\n".into(),
            job: Some(7),
            running,
            exit,
            timed_out,
            ..Default::default()
        };
        let running = job(true, None, false);
        assert_eq!(running.render(), "x\n(started background job 7)");
        for (result, want) in [
            (running, "is still running"),
            (job(false, Some(0), false), "finished (exit 0)"),
            (job(false, Some(2), false), "finished (exit 2)"),
            (job(false, None, false), "finished"),
            (job(false, None, true), "timed out and was killed"),
        ] {
            let want = format!("x\n(background job 7 {want})");
            assert_eq!(result.render_poll(7), want);
        }
    }

    /// A trivial in-process sandbox: `exec` echoes the command, so `BashTool`
    /// can be exercised end-to-end (dispatch, `on_init`, `on_teardown`) with no
    /// Docker.
    #[derive(Default)]
    struct MockSandbox {
        started: bool,
        torn_down: bool,
        restarts: usize,
        kills: usize,
    }

    #[async_trait::async_trait]
    impl BashSandbox for MockSandbox {
        async fn start(&mut self) -> Result<Ready, BashError> {
            self.started = true;
            Ok(Ready {
                protocol: PROTOCOL_VERSION,
                bashd: "mock".into(),
                shell: "/bin/bash".into(),
                persist_cwd: false,
            })
        }
        async fn exec(
            &mut self,
            command: Command,
        ) -> Result<ExecResult, BashError> {
            let echoed = match command {
                Command::Known(Known::Run { command, .. }) => {
                    command.into_owned()
                }
                other => format!("{other:?}"),
            };
            Ok(ExecResult {
                stdout: echoed,
                exit: Some(0),
                ..Default::default()
            })
        }
        async fn poll(&mut self, job: u64) -> Result<ExecResult, BashError> {
            Ok(ExecResult {
                stdout: format!("output of job {job}"),
                exit: Some(0),
                ..Default::default()
            })
        }
        async fn wait(
            &mut self,
            job: u64,
            _timeout: Option<Duration>,
        ) -> Result<ExecResult, BashError> {
            Ok(ExecResult {
                stdout: format!("job {job} done"),
                exit: Some(0),
                ..Default::default()
            })
        }
        async fn kill(&mut self, _job: u64) -> Result<(), BashError> {
            self.kills += 1;
            Ok(())
        }
        async fn restart(&mut self) -> Result<(), BashError> {
            self.restarts += 1;
            Ok(())
        }
        async fn teardown(&mut self) -> Result<(), BashError> {
            self.torn_down = true;
            Ok(())
        }
    }

    #[tokio::test]
    async fn bashtool_dispatches_and_lifecycles() {
        let mut tool = BashTool::new(MockSandbox::default());
        let mut prompt = crate::Prompt::default();

        // The advertised def is the predefined server tool, routed bare.
        let defs = tool.definitions();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].name(), "bash");

        tool.on_init(&mut prompt).await.unwrap();
        assert!(tool.sandbox().started);

        // A run command echoes through.
        let result = tool
            .call(
                Use::new("bash", serde_json::json!({ "command": "echo hi" }))
                    .with_id("u1"),
            )
            .await;
        assert!(!result.is_error(), "{}", result.content);
        assert!(result.content.to_string().contains("echo hi"));

        // `restart` routes to the sandbox layer.
        let restarted = tool
            .call(
                Use::new("bash", serde_json::json!({ "restart": true }))
                    .with_id("u2"),
            )
            .await;
        assert!(!restarted.is_error());
        assert_eq!(tool.sandbox().restarts, 1);

        // `poll` routes to the sandbox and renders its output.
        let polled = tool
            .call(
                Use::new("bash", serde_json::json!({ "poll": 7 }))
                    .with_id("u3"),
            )
            .await;
        assert!(!polled.is_error(), "{}", polled.content);
        let text = polled.content.to_string();
        assert!(text.contains("output of job 7"), "{text}");
        assert!(text.contains("background job 7 finished"), "{text}");

        // `kill` routes to the sandbox layer.
        let killed = tool
            .call(
                Use::new("bash", serde_json::json!({ "kill": 7 }))
                    .with_id("u4"),
            )
            .await;
        assert!(!killed.is_error());
        assert!(
            killed
                .content
                .to_string()
                .contains("killed background job 7")
        );
        assert_eq!(tool.sandbox().kills, 1);

        tool.on_teardown(&mut prompt).await.unwrap();
        assert!(tool.sandbox().torn_down);
    }

    /// The predefined def has no description, so the system prompt tells the
    /// model that shell state is lost: once, beside what it says already, and
    /// as the sandbox is now.
    #[tokio::test]
    async fn the_model_is_told_what_persists() {
        let [no_cwd, cwd] = STATE_NOTES.map(String::from);
        let said = |prompt: &crate::Prompt| -> Vec<String> {
            let system = prompt.system.as_ref().unwrap();
            system.iter().map(ToString::to_string).collect()
        };

        let mut prompt = crate::Prompt::default().system("Be brief.");
        for _ in 0..2 {
            let mut tool = BashTool::new(MockSandbox::default());
            tool.on_init(&mut prompt).await.unwrap();
            assert_eq!(said(&prompt), ["Be brief.", &no_cwd]);
        }
        note_state(&mut prompt, true);
        assert_eq!(said(&prompt), ["Be brief.", &cwd]);
        assert!(cwd.contains("but not the working directory"), "{cwd}");

        let mut bare = crate::Prompt::default();
        note_state(&mut bare, false);
        assert_eq!(said(&bare), [no_cwd]);
    }

    #[test]
    fn bash_definition_roundtrips() {
        use crate::tool::{Bash, MethodDef, ServerMethodDef};
        // Request-side wire shape: a bare versioned `type` + `name`, no schema.
        let server: ServerMethodDef = crate::utils::roundtrip(
            r#"{"type":"bash_20250124","name":"bash"}"#,
        );
        assert!(matches!(server, ServerMethodDef::Bash(_)));
        // `add_tool(Bash::latest())` wraps it as a `MethodDef::Server`.
        let def: MethodDef = Bash::latest().into();
        assert_eq!(
            serde_json::to_value(&def).unwrap(),
            serde_json::json!({ "type": "bash_20250124", "name": "bash" }),
        );
    }
}
