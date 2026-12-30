//! [`RichBash`] — the bash tool as a *typed, multi-method* tool, the ergonomic
//! counterpart to the predefined [`BashTool`](crate::tool::bash::BashTool).
//!
//! Where [`BashTool`](crate::tool::bash::BashTool) exposes Anthropic's single
//! trained `bash` tool (one enum-shaped schema, `command`/`restart`),
//! `RichBash` uses this crate's Tool/Method split: one method per operation —
//! `run`/`restart`/`check_output`/`kill` — each with its own flat
//! `type: object` schema. The model sees them as distinct tools (`bash__run`,
//! `bash__check_output`, …). This sidesteps Anthropic's rule that a tool
//! `input_schema` may not be a top-level union (`anyOf`/`oneOf`/`allOf`), which
//! a single enum-shaped schema would be.
//!
//! Background jobs *call back*: `run` with `background: true` returns a job id
//! immediately and spawns a watcher ([`BashSandbox::watch`]) that pushes the
//! result as a [`User`](crate::prompt::message::Role::User) notification when
//! the job finishes — so the model is told, instead of polling. `check_output`
//! remains for peeking at a running job's output meanwhile. The watcher needs
//! the `tokio` feature (this whole module is gated on it).
//!
//! Every watched job gets exactly one such note, which [completes] its `run`
//! call: also if the job is killed, can't be watched to its end, or is still
//! running at teardown. So a driver that waits for it doesn't wait forever.
//!
//! [completes]: crate::tool::Notification::completes

use std::{borrow::Cow, collections::HashMap};

use schemars::JsonSchema;
use serde::Deserialize;
use tokio::task::JoinHandle;

use super::{BashSandbox, Command, ExecResult, Known};
use crate::{
    Prompt,
    prompt::message::{Content, Role},
    tool::{Mailbox, Notifications, tool},
};

/// A thread-safe boxed error — the [`Tool`](crate::tool::Tool) lifecycle-hook
/// error type.
type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Args for `run`: a shell command, optionally backgrounded / time-limited.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Run {
    /// The shell command to run.
    pub command: String,
    /// Run detached: return a job id immediately and notify you when it
    /// finishes (no need to poll). Use `check_output` to peek meanwhile.
    #[serde(default)]
    pub background: Option<bool>,
    /// Kill the command and report a timeout if it runs longer than this many
    /// seconds. 0 is no limit, as is leaving it out.
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

/// Args for `restart`: none — the macro requires an `Args` type per method, so
/// this is an empty object (the model sends `{}`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Restart {}

/// Args for `check_output`: which background job to inspect.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CheckOutput {
    /// The id of the background job whose new output to return.
    pub job: u64,
}

/// Args for `kill`: which background job to stop.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Kill {
    /// The id of the background job to stop.
    pub job: u64,
}

/// The bash tool as a typed, multi-method tool with background-completion
/// callbacks. See the [module docs](self).
///
/// Holds the sandbox boxed (rather than a generic `S`) so the `#[tool]` macro's
/// generated impls stay monomorphic — bash work is network-bound, so the dyn
/// dispatch is free in practice.
pub struct RichBash {
    sandbox: Box<dyn BashSandbox>,
    /// Push channel for background-job completion notifications. When boxed in a
    /// [`ToolBox`](crate::tool::ToolBox), `connect` swaps this for the box's
    /// aggregate handle.
    mailbox: Mailbox,
    /// One completion-watcher per in-flight background job, aborted on `kill`
    /// and at teardown.
    watchers: HashMap<u64, Watcher>,
}

/// The task that waits for a background job, and the `run` call that started
/// the job, which its one note completes.
struct Watcher {
    task: JoinHandle<()>,
    call_id: Cow<'static, str>,
}

impl RichBash {
    /// A rich bash tool over `sandbox`.
    pub fn new(sandbox: impl BashSandbox + 'static) -> Self {
        Self {
            sandbox: Box::new(sandbox),
            mailbox: Mailbox::new("bash"),
            watchers: HashMap::new(),
        }
    }

    /// Spawn a completion-watcher for a freshly-started background `job`: it
    /// follows the job over an independent connection ([`BashSandbox::watch`])
    /// and pushes the result as a `User` notification when it finishes. A no-op
    /// if the sandbox can't watch out-of-band (jobs stay `check_output`-only).
    /// `call_id` is the `run` call that started it, which the note
    /// [completes](crate::tool::Notification::completes).
    fn watch_job(&mut self, job: u64, call_id: Cow<'static, str>) {
        let Some(future) = self.sandbox.watch(job) else {
            return;
        };
        // A send-only handle on the same channel, owned by the watcher task.
        let mailbox = self.mailbox.derive(self.mailbox.source().to_string());
        let id = call_id.clone();
        let task = tokio::spawn(async move {
            let note = match future.await {
                Ok(result) => completion_note(job, &result),
                Err(error) => format!(
                    "background job {job} can no longer be watched ({error}), \
                     and may still run: see check_output"
                ),
            };
            // No one is subscribed: there is no one to tell.
            let _ = mailbox.send(note, [Role::User], Some(id));
        });
        self.watchers.insert(job, Watcher { task, call_id });
    }

    /// Stop watching `job` and say in its watcher's place that it `ended`,
    /// unless that had its say already.
    async fn unwatch(&mut self, job: u64, ended: impl std::fmt::Display) {
        let Some(Watcher { task, call_id }) = self.watchers.remove(&job) else {
            return;
        };
        task.abort();
        // The task sends its note without a pause after the job's end, so a
        // cancelled one has sent none.
        if task.await.is_err_and(|error| error.is_cancelled()) {
            let note = format!("background job {job} {ended}");
            // No one is subscribed: there is no one to tell.
            let _ = self.mailbox.send(note, [Role::User], Some(call_id));
        }
    }
}

#[tool(name = "bash")]
impl RichBash {
    /// Run a shell command. Each gets a fresh shell: shell state (variables,
    /// functions, and the working directory unless the sandbox is set to keep
    /// it) doesn't persist between commands, so keep state in files. For
    /// anything long-running, set `background: true` — you'll be notified when
    /// it finishes, so you don't have to wait or poll.
    #[method]
    async fn run(
        &mut self,
        args: Run,
        #[call_id] call_id: Cow<'static, str>,
    ) -> Result<Content, Content> {
        let command = Command::Known(Known::Run {
            command: args.command.into(),
            background: args.background,
            timeout_secs: args.timeout_secs,
        });
        match self.sandbox.exec(command).await {
            Ok(result) => {
                // A backgrounded run comes back still running with a job id —
                // watch it so its completion is pushed.
                if result.running
                    && let Some(job) = result.job
                {
                    self.watch_job(job, call_id);
                }
                Ok(result.render().into())
            }
            Err(e) => Err(e.to_string().into()),
        }
    }

    /// Reset the session: stop all background jobs and whatever else your
    /// commands left running (except what you started with `setsid`), and
    /// return to the default working directory.
    #[method]
    async fn restart(&mut self, _args: Restart) -> Result<Content, Content> {
        match self.sandbox.restart().await {
            Ok(()) => Ok("bash session restarted".into()),
            Err(e) => Err(e.to_string().into()),
        }
    }

    /// Get what a background job has written since you last checked it (the
    /// first time: all of it so far). Earlier output is not repeated. You're
    /// notified automatically when the job finishes, so use this only to peek
    /// at a still-running job.
    #[method]
    async fn check_output(
        &mut self,
        args: CheckOutput,
    ) -> Result<Content, Content> {
        match self.sandbox.poll(args.job).await {
            Ok(result) => Ok(result.render_poll(args.job).into()),
            Err(e) => Err(e.to_string().into()),
        }
    }

    /// Stop a background job (TERM→grace→KILL).
    #[method]
    async fn kill(&mut self, args: Kill) -> Result<Content, Content> {
        match self.sandbox.kill(args.job).await {
            Ok(()) => {
                self.unwatch(args.job, "was killed").await;
                Ok(format!("killed background job {}", args.job).into())
            }
            Err(e) => Err(e.to_string().into()),
        }
    }

    /// Boot the sandbox (launch the container + `bashd`).
    #[on_init]
    async fn start(&mut self, _prompt: &mut Prompt) -> Result<(), BoxError> {
        self.sandbox.start().await?;
        Ok(())
    }

    /// Tell of the jobs still running, which end with the sandbox, then tear
    /// it down. A resumed conversation gets the notes.
    #[on_teardown]
    async fn stop(&mut self, _prompt: &mut Prompt) -> Result<(), BoxError> {
        let mut jobs: Vec<u64> = self.watchers.keys().copied().collect();
        jobs.sort_unstable();
        for job in jobs {
            self.unwatch(job, "was stopped: the sandbox was shut down")
                .await;
        }
        self.sandbox.teardown().await?;
        Ok(())
    }

    /// Adopt a [`ToolBox`](crate::tool::ToolBox)'s aggregate mailbox.
    #[connect]
    fn connect(&mut self, mailbox: Mailbox) {
        self.mailbox = mailbox;
    }

    /// Hand out the consumer end of our mailbox (standalone); `None` once boxed,
    /// where the box owns consumption.
    #[subscribe]
    fn subscribe(&mut self) -> Option<Notifications> {
        self.mailbox.subscribe()
    }
}

/// Format a finished background job's [`ExecResult`] as a notification body.
fn completion_note(job: u64, result: &ExecResult) -> String {
    let output = result.output();
    let mut note = format!("{}:\n{}", result.ending(job), output.trim_end());
    result.push_advice(&mut note);
    note
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::tool::bash::TRUNCATED;
    use crate::tool::{
        Tool, Use,
        bash::{BashError, PROTOCOL_VERSION, Ready},
    };

    /// A scripted sandbox: `run` of a command starting with `bg` backgrounds
    /// as job 7, `fail` makes every operation error, and `watch` (when on)
    /// resolves at once with a finished job, or as `watched` says. With
    /// `ended`, `kill` finds the job over, as `bashd` does.
    #[derive(Default)]
    struct Fake {
        fail: bool,
        ended: bool,
        watch: bool,
        watched: Watched,
    }

    /// How watching a job goes.
    #[derive(Clone, Copy, Default)]
    enum Watched {
        #[default]
        Finishes,
        Fails,
        Runs,
    }

    impl Fake {
        fn check(&self) -> Result<(), BashError> {
            match self.fail {
                true => Err(BashError::Backend("sandbox down".into())),
                false => Ok(()),
            }
        }
    }

    #[async_trait::async_trait]
    impl BashSandbox for Fake {
        async fn start(&mut self) -> Result<Ready, BashError> {
            self.check()?;
            Ok(Ready {
                protocol: PROTOCOL_VERSION,
                bashd: "fake".into(),
                shell: "/bin/bash".into(),
                persist_cwd: false,
            })
        }
        async fn exec(
            &mut self,
            command: Command,
        ) -> Result<ExecResult, BashError> {
            self.check()?;
            let Command::Known(Known::Run { command, .. }) = command else {
                unreachable!("RichBash only sends run")
            };
            Ok(match command.strip_prefix("bg") {
                Some(_) => ExecResult {
                    running: true,
                    job: Some(7),
                    ..Default::default()
                },
                None => ExecResult {
                    stdout: command.into_owned(),
                    exit: Some(0),
                    ..Default::default()
                },
            })
        }
        async fn poll(&mut self, job: u64) -> Result<ExecResult, BashError> {
            self.check()?;
            Ok(ExecResult {
                stdout: format!("partial {job}"),
                running: true,
                ..Default::default()
            })
        }
        async fn wait(
            &mut self,
            job: u64,
            _timeout: Option<Duration>,
        ) -> Result<ExecResult, BashError> {
            self.poll(job).await
        }
        async fn kill(&mut self, _job: u64) -> Result<(), BashError> {
            if self.ended {
                return Err(BashError::Protocol("already finished".into()));
            }
            self.check()
        }
        async fn restart(&mut self) -> Result<(), BashError> {
            self.check()
        }
        async fn teardown(&mut self) -> Result<(), BashError> {
            self.check()
        }
        fn watch(
            &self,
            _job: u64,
        ) -> Option<
            futures::future::BoxFuture<'static, Result<ExecResult, BashError>>,
        > {
            let watched = self.watched;
            self.watch.then(|| {
                Box::pin(async move {
                    match watched {
                        Watched::Finishes => {}
                        Watched::Fails => {
                            return Err(BashError::Backend("gone".into()));
                        }
                        Watched::Runs => std::future::pending().await,
                    }
                    Ok(ExecResult {
                        stdout: "built".into(),
                        stderr: "1 warning".into(),
                        exit: Some(0),
                        ..Default::default()
                    })
                }) as _
            })
        }
    }

    async fn call(
        tool: &mut RichBash,
        method: &str,
        input: serde_json::Value,
    ) -> (bool, String) {
        let result = tool
            .call(Use::new(format!("bash__{method}"), input).with_id("id"))
            .await;
        (result.is_error(), result.content.to_string())
    }

    #[test]
    fn one_flat_method_per_operation() {
        let tool = RichBash::new(Fake::default());
        let mut names: Vec<String> = tool
            .definitions()
            .iter()
            .map(|def| def.name().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "bash__check_output",
                "bash__kill",
                "bash__restart",
                "bash__run"
            ]
        );
    }

    /// What the model reads before it relies on a variable it set.
    #[test]
    fn run_says_that_shell_state_is_lost() {
        let defs = RichBash::new(Fake::default()).definitions();
        let run = defs.iter().find(|def| def.name() == "bash__run").unwrap();
        let run = serde_json::to_value(run).unwrap();
        let description = run["description"].as_str().unwrap();
        assert!(
            description.contains("doesn't persist between commands"),
            "{description}"
        );
        assert!(description.contains("keep state in files"));
    }

    /// The bug: `check_output` promised the output so far, and gives only what
    /// is new, so a model took the rest for lost.
    #[test]
    fn check_output_says_that_it_is_only_what_is_new() {
        let defs = RichBash::new(Fake::default()).definitions();
        let check = defs.iter().find(|def| def.name() == "bash__check_output");
        let check = serde_json::to_value(check.unwrap()).unwrap();
        let description = check["description"].as_str().unwrap();
        assert!(description.contains("since you last"), "{description}");
        assert!(description.contains("not repeated"), "{description}");
        let job = &check["input_schema"]["properties"]["job"]["description"];
        assert!(job.as_str().unwrap().contains("new output"), "{job}");
    }

    #[tokio::test]
    async fn background_completion_is_pushed() {
        let mut tool = RichBash::new(Fake {
            watch: true,
            ..Default::default()
        });
        let mut notes = Tool::subscribe(&mut tool).expect("standalone");
        let mut prompt = Prompt::default();
        tool.on_init(&mut prompt).await.unwrap();

        let (err, text) =
            call(&mut tool, "run", json!({ "command": "echo hi" })).await;
        assert!(!err && text.contains("echo hi"), "{text}");

        let (err, _) = call(
            &mut tool,
            "run",
            json!({ "command": "bg make", "background": true }),
        )
        .await;
        assert!(!err);
        let note = notes.recv().await.expect("a completion note");
        assert_eq!(note.preferred_roles, [Role::User]);
        assert_eq!(note.completes.as_deref(), Some("id"), "the run call");
        assert_eq!(
            note.content.to_string(),
            "background job 7 finished (exit 0):\nbuilt\n1 warning"
        );

        let (err, text) =
            call(&mut tool, "check_output", json!({ "job": 7 })).await;
        assert!(!err && text.contains("partial 7"), "{text}");
        assert!(text.contains("still running"), "{text}");
        let (err, text) = call(&mut tool, "kill", json!({ "job": 7 })).await;
        assert!(!err && text.contains("killed background job 7"), "{text}");
        let (err, text) = call(&mut tool, "restart", json!({})).await;
        assert!(!err && text.contains("restarted"), "{text}");

        tool.on_teardown(&mut prompt).await.unwrap();
    }

    /// A driver that answered `run` with a running result waits for the note
    /// that completes it: one comes however the job ends, and only one.
    #[tokio::test]
    async fn a_killed_or_lost_job_completes_its_call() {
        for (watched, kill, says) in [
            (Watched::Runs, true, "background job 7 was killed"),
            (Watched::Fails, false, "can no longer be watched"),
            (Watched::Fails, true, "can no longer be watched"),
            (Watched::Finishes, true, "background job 7 finished"),
        ] {
            let mut tool = RichBash::new(Fake {
                watch: true,
                watched,
                ..Default::default()
            });
            let mut notes = Tool::subscribe(&mut tool).unwrap();
            call(&mut tool, "run", json!({ "command": "bg a" })).await;
            let ended = !matches!(watched, Watched::Runs);
            let mut note = None;
            if ended {
                note = notes.recv().await;
            }
            if kill {
                call(&mut tool, "kill", json!({ "job": 7 })).await;
            }
            if !ended {
                note = notes.recv().await;
            }
            let note = note.unwrap();
            assert_eq!(note.completes.as_deref(), Some("id"), "{says}");
            let text = note.content.to_string();
            assert!(text.contains(says), "{text}");
            assert!(notes.try_recv().is_err(), "one note");
        }
    }

    /// A job that ended before its `kill` says so itself: the refused `kill`
    /// takes nothing from its note.
    #[tokio::test]
    async fn a_kill_that_came_too_late_leaves_the_note() {
        let mut tool = RichBash::new(Fake {
            watch: true,
            ended: true,
            ..Default::default()
        });
        let mut notes = Tool::subscribe(&mut tool).unwrap();
        call(&mut tool, "run", json!({ "command": "bg a" })).await;
        let (err, text) = call(&mut tool, "kill", json!({ "job": 7 })).await;
        assert!(err && text.contains("already finished"), "{text}");
        let note = notes.recv().await.unwrap();
        assert_eq!(note.completes.as_deref(), Some("id"));
        let text = note.content.to_string();
        assert!(text.contains("job 7 finished (exit 0)"), "{text}");
        assert!(notes.try_recv().is_err(), "one note");
    }

    #[tokio::test]
    async fn unwatchable_jobs_and_teardown_abort_watchers() {
        // Without `watch`, a background job stays check_output-only.
        let mut tool = RichBash::new(Fake::default());
        let mut notes = Tool::subscribe(&mut tool).unwrap();
        call(&mut tool, "run", json!({ "command": "bg a" })).await;
        assert!(tool.watchers.is_empty());
        assert!(notes.try_recv().is_err());

        // Boxed: `connect` swaps in the box's mailbox, and the tool no longer
        // hands out its own consumer end.
        let mut shared = Mailbox::new("box");
        let mut shared_notes = shared.subscribe().unwrap();
        let mut tool = RichBash::new(Fake {
            watch: true,
            ..Default::default()
        });
        Tool::connect(&mut tool, shared);
        assert!(Tool::subscribe(&mut tool).is_none());
        call(&mut tool, "run", json!({ "command": "bg b" })).await;
        let note = shared_notes.recv().await.unwrap();
        assert_eq!(&*note.source, "box");
        tool.on_teardown(&mut Prompt::default()).await.unwrap();
        assert!(tool.watchers.is_empty());
    }

    /// A job that ends with the sandbox gets its one note too, and one that
    /// had its note gets no second.
    #[tokio::test]
    async fn teardown_completes_running_jobs() {
        for watched in [Watched::Runs, Watched::Finishes] {
            let mut tool = RichBash::new(Fake {
                watch: true,
                watched,
                ..Default::default()
            });
            let mut notes = Tool::subscribe(&mut tool).unwrap();
            call(&mut tool, "run", json!({ "command": "bg a" })).await;
            let says = match watched {
                Watched::Runs => "background job 7 was stopped",
                _ => "background job 7 finished",
            };
            let mut early = None;
            if !matches!(watched, Watched::Runs) {
                early = notes.recv().await;
            }
            tool.on_teardown(&mut Prompt::default()).await.unwrap();
            let note = early.or_else(|| notes.try_recv().ok()).unwrap();
            assert_eq!(note.completes.as_deref(), Some("id"));
            let text = note.content.to_string();
            assert!(text.contains(says), "{text}");
            assert!(notes.try_recv().is_err(), "one note");
        }
    }

    #[tokio::test]
    async fn sandbox_errors_reach_the_model() {
        let mut tool = RichBash::new(Fake {
            fail: true,
            ..Default::default()
        });
        for (method, input) in [
            ("run", json!({ "command": "ls" })),
            ("check_output", json!({ "job": 1 })),
            ("kill", json!({ "job": 1 })),
            ("restart", json!({})),
        ] {
            let (err, text) = call(&mut tool, method, input).await;
            assert!(err && text.contains("sandbox down"), "{method}: {text}");
        }
        let mut prompt = Prompt::default();
        assert!(tool.on_init(&mut prompt).await.is_err());
        assert!(tool.on_teardown(&mut prompt).await.is_err());
    }

    #[test]
    fn completion_note_formats() {
        let result = |stdout: &str, stderr: &str, exit| ExecResult {
            stdout: stdout.into(),
            stderr: stderr.into(),
            exit,
            ..Default::default()
        };
        assert_eq!(
            completion_note(1, &result("out\n", "", Some(2))),
            "background job 1 finished (exit 2):\nout"
        );
        assert_eq!(
            completion_note(2, &result("", "err", None)),
            "background job 2 finished:\nerr"
        );
        assert_eq!(
            completion_note(3, &result("out\n", "err\n", Some(0))),
            "background job 3 finished (exit 0):\nout\nerr"
        );
        let cut = ExecResult {
            timed_out: true,
            truncated: true,
            advice: Some("a hint".into()),
            ..result("out\n", "", Some(143))
        };
        assert_eq!(
            completion_note(4, &cut),
            format!(
                "background job 4 timed out and was killed (exit 143):\nout\n\
                 ({TRUNCATED})\n(a hint)"
            )
        );
    }
}
