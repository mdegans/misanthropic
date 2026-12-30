//! The HTTP side: the browser's endpoints, and the worker that runs the
//! conversation one beat at a time.
//!
//! - `GET /events`: server-sent events. The current [`View`] on connect,
//!   then every change and the stream of a turn in progress (with what the
//!   display flags withhold left out).
//! - `POST /message`: a [`UserMessage`] to seat. Queued; beats run in order.
//! - `POST /load?name=…`: a saved [`Prompt`] as the body, set up exactly as
//!   `--load` would (see [`crate::load`]). Refused with 400 and the reason.
//! - `GET /prompt.json`: the whole prompt, as a download. The page links it
//!   for Save, so it never holds or renders more than the [`View`].
//!
//! A `POST` may be of any size: the limit is the API's, and the page is told
//! when it refuses a request.
//!
//! Every route is behind [`crate::guard`]: loopback `Host` only, JSON
//! `POST`s only, CORS for the frontend's origins only.
//!
//! [`View`]: model::view::View
//! [`Prompt`]: misanthropic::Prompt

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    routing::{get, post},
    Json, Router,
};
use futures::{pin_mut, Stream, StreamExt};
use misanthropic::{
    prompt::{message::Block, UserMessage},
    stream::{self, Delta, FilterExt},
};
use model::{
    response::{Error, Response, Success},
    view::Display,
};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex};
use tokio_stream::wrappers::{
    errors::BroadcastStreamRecvError, BroadcastStream,
};

use crate::{
    guard::{self, Guard},
    load,
    session::{Reply, Session, Settings},
};

/// Resumes of a paused server-tool turn allowed in one beat, before the
/// turn is handed back with a notice.
pub const MAX_PAUSES: usize = 8;

/// What the worker is asked to do. One at a time through a small channel,
/// so the `Load` variant's size is not worth a box.
#[allow(clippy::large_enum_variant)]
enum Job {
    /// Seat the person's message and run the model to quiescence.
    User(UserMessage),
    /// Replace the conversation with a prompt dropped into the browser.
    Load {
        prompt: misanthropic::Prompt,
        name: String,
        done: oneshot::Sender<Result<(), String>>,
    },
}

/// Shared by the handlers. Cheap to clone.
#[derive(Clone)]
pub struct AppState {
    session: Arc<Mutex<Session>>,
    jobs: mpsc::Sender<Job>,
    events: broadcast::Sender<String>,
}

impl AppState {
    /// The conversation's banner, as the page shows it.
    pub async fn banner(&self) -> model::view::Banner {
        self.session.lock().await.view().banner
    }
}

/// The worker's half: the only code that changes the conversation.
pub struct Worker {
    session: Arc<Mutex<Session>>,
    jobs: mpsc::Receiver<Job>,
    events: broadcast::Sender<String>,
    client: misanthropic::Client,
    dump: Dump,
    log_content: bool,
}

/// `--dump [BASE]`: where to save after every exchange.
#[derive(Debug, Clone, Default)]
pub enum Dump {
    /// Not saving.
    #[default]
    Off,
    /// Saving to `BASE.<timestamp>.json`, BASE given or derived from the
    /// loaded file's name (in the current directory, never beside it).
    On(Option<PathBuf>),
}

impl Dump {
    /// The file for a conversation from `source` (a file name, or `None`
    /// for a fresh chat), stamped now so one conversation is one file.
    pub fn path(&self, source: Option<&str>) -> Option<PathBuf> {
        let Dump::On(base) = self else { return None };
        let base = base.clone().unwrap_or_else(|| {
            let stem = source
                .map(Path::new)
                .and_then(Path::file_stem)
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "chat".into());
            PathBuf::from(stem)
        });
        let now = time::OffsetDateTime::now_utc();
        let stamp = format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        let mut name = base.into_os_string();
        name.push(format!(".{stamp}.json"));
        Some(name.into())
    }
}

/// The state for [`app`], and the [`Worker`] to run beside it.
pub fn state(
    mut session: Session,
    client: misanthropic::Client,
    dump: Dump,
    log_content: bool,
) -> (AppState, Worker) {
    let source = session.view().banner.source;
    session.set_dump(dump.path(source.as_deref()));
    let session = Arc::new(Mutex::new(session));
    let (jobs_tx, jobs) = mpsc::channel(16);
    let (events, _) = broadcast::channel(1024);
    let state = AppState {
        session: session.clone(),
        jobs: jobs_tx,
        events: events.clone(),
    };
    let worker = Worker {
        session,
        jobs,
        events,
        client,
        dump,
        log_content,
    };
    (state, worker)
}

/// The routes over `state`, behind `guard` and CORS for `origins`,
/// independent of where the worker's [`misanthropic::Client`] sends its
/// requests (tests point it at a local fake).
pub fn app(state: AppState, guard: Guard, origins: &[HeaderValue]) -> Router {
    Router::new()
        .route("/events", get(events))
        .route("/message", post(message))
        .route("/load", post(load_prompt))
        .route("/prompt.json", get(download))
        // axum's own is 2 MB, less than many a PDF or saved prompt.
        .layer(DefaultBodyLimit::disable())
        .layer(guard::cors(origins))
        // Outermost: a foreign Host or a non-JSON POST never reaches CORS
        // or a handler.
        .layer(axum::middleware::from_fn_with_state(guard, guard::check))
        .with_state(state)
}

fn encode(response: &Response) -> String {
    // Every type in a `Response` serializes; a failure is a bug, and is
    // reported in its place rather than dropped.
    serde_json::to_string(response).unwrap_or_else(|e| {
        format!(r#"{{"Err":{{"stream":{{"message":"unserializable: {e}"}}}}}}"#)
    })
}

async fn view_of(session: &Mutex<Session>) -> String {
    encode(&Ok(Success::View(session.lock().await.view())))
}

/// `GET /events`.
async fn events(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, std::convert::Infallible>>> {
    let receiver = state.events.subscribe();
    let first = view_of(&state.session).await;
    let session = state.session.clone();
    let stream = async_stream::stream! {
        yield Ok(Event::default().event("response").data(first));
        let updates = BroadcastStream::new(receiver);
        pin_mut!(updates);
        while let Some(update) = updates.next().await {
            let data = match update {
                Ok(data) => data,
                // Too slow to keep up: what was missed is in the view.
                Err(BroadcastStreamRecvError::Lagged(n)) => {
                    log::warn!("an event stream lagged by {n} events; resent the view");
                    view_of(&session).await
                }
            };
            yield Ok(Event::default().event("response").data(data));
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// `POST /message`.
async fn message(
    State(state): State<AppState>,
    Json(message): Json<UserMessage>,
) -> StatusCode {
    match state.jobs.send(Job::User(message)).await {
        Ok(()) => StatusCode::ACCEPTED,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// `POST /load?name=…`.
async fn load_prompt(
    State(state): State<AppState>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    body: Bytes,
) -> (StatusCode, String) {
    let name = query
        .get("name")
        .cloned()
        .unwrap_or_else(|| "dropped.json".into());
    let prompt = match load::parse(&body, Some(&name)) {
        Ok(prompt) => prompt,
        Err(e) => {
            log::warn!("refused a dropped prompt: {e}");
            return (StatusCode::BAD_REQUEST, format!("{name}: {e}"));
        }
    };
    let (done, result) = oneshot::channel();
    let job = Job::Load { prompt, name, done };
    if state.jobs.send(job).await.is_err() {
        return (StatusCode::SERVICE_UNAVAILABLE, "the worker stopped".into());
    }
    match result.await {
        Ok(Ok(())) => (StatusCode::OK, "loaded".into()),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e),
        Err(_) => {
            (StatusCode::SERVICE_UNAVAILABLE, "the worker stopped".into())
        }
    }
}

/// `GET /prompt.json`.
async fn download(State(state): State<AppState>) -> impl IntoResponse {
    let session = state.session.lock().await;
    let name = session
        .view()
        .banner
        .source
        .unwrap_or_else(|| "prompt.json".into());
    match serde_json::to_string_pretty(&session.prompt) {
        Ok(json) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/json".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!(
                        "attachment; filename=\"{}\"",
                        name.replace('"', "")
                    ),
                ),
            ],
            json,
        )
            .into_response(),
        Err(e) => {
            log::error!("could not serialize the prompt for download: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
        }
    }
}

/// Where a turn's stream is, for [`shown_event`].
#[derive(Debug, Default)]
pub struct Shown {
    /// The turn's blocks so far, for a withheld call's index.
    blocks: usize,
    /// The open block, if it is withheld and of a kind the crate doesn't
    /// know: its deltas are too, whatever theirs is.
    unknown: Option<usize>,
}

/// The stream event as the page may see it, or `None` to withhold it.
///
/// Only the stream's own events are forwarded; the assembled message
/// arrives as the next view. Thinking deltas are withheld unless
/// `--show-thinking`; tool calls (which the stream hands over whole, as one
/// event at the block's end) and server tool results unless
/// `--print-tool-calls`. A withheld block still starts, as empty text, so
/// the page's block indices stay right.
pub fn shown_event(
    display: Display,
    turn: &mut Shown,
    event: stream::Event,
) -> Option<stream::Event> {
    use stream::Event as E;
    let blank = |index| E::ContentBlockStart {
        index,
        content_block: Block::from(""),
    };
    match event {
        E::MessageStart { .. } => {
            *turn = Shown::default();
            Some(event)
        }
        E::ContentBlockStop { .. }
        | E::MessageDelta { .. }
        | E::MessageStop => Some(event),
        E::ContentBlockStart {
            index,
            content_block,
        } => {
            turn.blocks = index + 1;
            let withheld = match &content_block {
                Block::Text { .. }
                | Block::Thought { .. }
                | Block::RedactedThought { .. } => false,
                _ => !display.tool_calls,
            };
            turn.unknown =
                (withheld && content_block.is_other()).then_some(index);
            Some(match withheld {
                true => blank(index),
                false => E::ContentBlockStart {
                    index,
                    content_block,
                },
            })
        }
        E::ToolUse { .. } | E::ServerToolUse { .. } | E::McpToolUse { .. } => {
            let index = turn.blocks;
            turn.blocks += 1;
            Some(match display.tool_calls {
                true => event,
                false => blank(index),
            })
        }
        E::ContentBlockDelta { index, .. } if turn.unknown == Some(index) => {
            None
        }
        E::ContentBlockDelta { ref delta, .. } => {
            let shown = match delta {
                Delta::Thought { .. }
                | Delta::RedactedThought { .. }
                | Delta::Signature { .. } => display.thinking,
                // A summary is withheld with its block, as a call is.
                // So is what no one here can tell the kind of.
                Delta::Json { .. }
                | Delta::Compaction { .. }
                | Delta::Other(_) => display.tool_calls,
                _ => true,
            };
            shown.then_some(event)
        }
        _ => None,
    }
}

/// How a beat ended, for the dump that follows it.
enum Ended {
    /// Seated what it seated.
    Kept,
    /// Undone back to its checkpoint.
    Undone,
}

impl Worker {
    /// Resume a paused tail the loaded prompt may end in, then run jobs
    /// until every sender is gone.
    pub async fn run(mut self) {
        self.resume_paused().await;
        while let Some(job) = self.jobs.recv().await {
            match job {
                Job::User(message) => self.beat(Some(message)).await,
                Job::Load { prompt, name, done } => {
                    let result = self.load(prompt, name).await;
                    let loaded = result.is_ok();
                    // The browser may have gone; the load stands either way.
                    let _ = done.send(result);
                    if loaded {
                        self.resume_paused().await;
                    }
                }
            }
        }
    }

    /// A loaded prompt ending in a server tool call with no result was
    /// paused mid-turn: let the model finish that turn before anyone types.
    async fn resume_paused(&mut self) {
        if self.session.lock().await.paused_tail() {
            log::info!(
                "the prompt ends in a paused server-tool turn; resuming it"
            );
            self.beat(None).await;
        }
    }

    fn send(&self, response: Response) {
        // No subscriber is fine: nobody is watching, the state still holds.
        let _ = self.events.send(encode(&response));
    }

    async fn send_view(&self) {
        let view = view_of(&self.session).await;
        let _ = self.events.send(view);
    }

    async fn load(
        &mut self,
        prompt: misanthropic::Prompt,
        name: String,
    ) -> Result<(), String> {
        let mut session = self.session.lock().await;
        let settings: Settings = session.settings().clone();
        let mut loaded =
            Session::loaded(prompt, name.clone(), vec![], settings)
                .map_err(|e| format!("{name}: {e}"))?;
        loaded.set_dump(self.dump.path(Some(&name)));
        log::info!(
            "loaded {name}: {} messages, {} tools",
            loaded.prompt.messages.len(),
            loaded.prompt.tools.as_deref().unwrap_or_default().len()
        );
        *session = loaded;
        drop(session);
        self.send_view().await;
        Ok(())
    }

    /// Save the transcript, if `--dump`: readable by its owner only, since
    /// it holds the whole prompt (an agent's memory included).
    async fn dump(&self) {
        let (path, json) = {
            let session = self.session.lock().await;
            let Some(path) = session.dump().cloned() else {
                return;
            };
            (path, serde_json::to_string_pretty(&session.prompt))
        };
        let result = match json {
            Ok(json) => write_private(&path, json.as_bytes()).await,
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            log::error!(
                "could not save the transcript to {}: {e}",
                path.display()
            );
            self.send(Ok(Success::Notice(format!(
                "Could not save the transcript to {}: {e}",
                path.display()
            ))));
        }
    }

    /// Run one beat (the person's `message`, or `None` to resume a paused
    /// turn), then save the transcript as the beat left it, kept or undone,
    /// so the file never holds turns the session no longer has.
    async fn beat(&mut self, message: Option<UserMessage>) {
        let ended = self.run_beat(message).await;
        if let Some(Ended::Kept | Ended::Undone) = ended {
            self.dump().await;
        }
    }

    /// Seat `message` and run the model until it stops calling tools, the
    /// round cap is reached, or a forced choice has filed once. A paused
    /// server-tool turn is resumed and does not count as a round. On any
    /// failure the whole beat is undone and the person told why. `None`
    /// when nothing was seated.
    async fn run_beat(
        &mut self,
        message: Option<UserMessage>,
    ) -> Option<Ended> {
        let checkpoint = {
            let mut session = self.session.lock().await;
            let checkpoint = session.checkpoint();
            if let Some(message) = message {
                if self.log_content {
                    log::debug!("user: {}", message.content);
                }
                if let Err(e) = session.seat_user(message) {
                    drop(session);
                    self.send(Err(Error::TurnOrder {
                        message: e.to_string(),
                    }));
                    return None;
                }
            }
            checkpoint
        };
        self.send_view().await;

        let (max_rounds, forced) = {
            let session = self.session.lock().await;
            (session.settings().max_tool_calls, session.forced())
        };
        let (mut rounds, mut pauses) = (0usize, 0usize);
        loop {
            let prompt = self.session.lock().await.prompt.clone();
            let reply = match self.complete(&prompt).await {
                Ok(reply) => reply,
                Err(error) => {
                    log::error!("{error}");
                    self.session.lock().await.restore(checkpoint);
                    self.send(Err(error));
                    self.send_view().await;
                    return Some(Ended::Undone);
                }
            };
            log::info!(
                "turn: model={} stop={:?} in={} cache_w={} cache_r={} out={}",
                reply.model,
                reply.stop_reason,
                reply.usage.input_tokens,
                reply.usage.cache_creation_input_tokens.unwrap_or(0),
                reply.usage.cache_read_input_tokens.unwrap_or(0),
                reply.usage.output_tokens,
            );
            if self.log_content {
                log::debug!("assistant: {}", reply.inner.content);
            }
            let outcome = self.session.lock().await.seat_reply(reply);
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(e) => {
                    self.session.lock().await.restore(checkpoint);
                    self.send(Err(Error::TurnOrder {
                        message: e.to_string(),
                    }));
                    self.send_view().await;
                    return Some(Ended::Undone);
                }
            };
            self.send_view().await;
            match outcome {
                Reply::Dropped(why) => {
                    log::warn!("dropped a turn: {why}");
                    self.session.lock().await.restore(checkpoint);
                    self.send(Ok(Success::Notice(why)));
                    self.send_view().await;
                    return Some(Ended::Undone);
                }
                Reply::Done => return Some(Ended::Kept),
                Reply::Cut(why) => {
                    log::warn!("a reply was cut short: {why}");
                    self.send(Ok(Success::Notice(why)));
                    return Some(Ended::Kept);
                }
                Reply::Paused => {
                    pauses += 1;
                    log::info!("a server tool paused the turn; resuming");
                    if pauses >= MAX_PAUSES {
                        self.send(Ok(Success::Notice(format!(
                            "A server tool paused the turn {MAX_PAUSES} \
                             times; it's your turn. Send anything to let \
                             it go on."
                        ))));
                        return Some(Ended::Kept);
                    }
                    continue;
                }
                Reply::Caught(n) => {
                    log::info!("caught {n} tool call(s) with the receipt");
                }
            }
            rounds += 1;
            if forced {
                // A forced choice never goes quiet on its own: one filing
                // per beat, then back to the person.
                return Some(Ended::Kept);
            }
            if rounds >= max_rounds {
                self.send(Ok(Success::Notice(format!(
                    "The tool budget ({max_rounds} rounds, --max-tool-calls) \
                     ran out; it's your turn."
                ))));
                return Some(Ended::Kept);
            }
        }
    }

    /// One streamed request, forwarded event by event (less what the
    /// display flags withhold), assembled.
    async fn complete(
        &self,
        prompt: &misanthropic::Prompt,
    ) -> Result<misanthropic::response::Message, Error> {
        let stream =
            self.client
                .stream(prompt)
                .await
                .map_err(|e| Error::Request {
                    message: e.to_string(),
                })?;
        let display = self.session.lock().await.settings().display;
        let mut partial = None;
        let stream = stream.with_message_ip(&mut partial);
        pin_mut!(stream);
        let mut assembled = None;
        let mut turn = Shown::default();
        while let Some(event) = stream.next().await {
            let event = event.map_err(|e| Error::Stream {
                message: e.to_string(),
            })?;
            if let stream::Event::Message { message } = event {
                assembled = Some(message);
                continue;
            }
            if let Some(event) = shown_event(display, &mut turn, event) {
                self.send(Ok(Success::Stream(event)));
            }
        }
        assembled.ok_or_else(|| Error::Stream {
            message: "the stream ended before the message did".into(),
        })
    }
}

/// Write `bytes` to `path`, creating it readable and writable by its owner
/// only (on unix), and tightening an existing file to the same.
async fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await.map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .await
            .map_err(|e| e.to_string())?;
    }
    file.write_all(bytes).await.map_err(|e| e.to_string())?;
    file.flush().await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use misanthropic::{
        prompt::message::{Block, Role},
        tool, Prompt,
    };
    use model::view::View;
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        fake_anthropic::{reply, sse_from_jsonl, FakeAnthropic, Part},
        session::{tests::transcript, Options, CAUGHT},
    };

    const WEB_SEARCH: &str = include_str!(
        "../../../misanthropic/test/data/server_tools/web_search.sse.stream.jsonl"
    );

    /// A backend wired to `fake`, its worker running, and a subscriber that
    /// sees everything sent from here on.
    struct Harness {
        state: AppState,
        events: broadcast::Receiver<String>,
    }

    impl Harness {
        fn new(session: Session, fake: &FakeAnthropic, dump: Dump) -> Self {
            let (state, worker) = state(session, fake.client(), dump, false);
            let events = state.events.subscribe();
            tokio::spawn(worker.run());
            Self { state, events }
        }

        /// Send `text` and collect every response until the beat ends (the
        /// worker goes quiet for a moment after its last view).
        async fn say(&mut self, text: &str) -> Vec<Response> {
            self.state.jobs.send(Job::User(text.into())).await.unwrap();
            let mut seen = Vec::new();
            while let Ok(Ok(data)) = tokio::time::timeout(
                std::time::Duration::from_millis(500),
                self.events.recv(),
            )
            .await
            {
                seen.push(serde_json::from_str(&data).unwrap());
            }
            seen
        }

        async fn prompt(&self) -> Prompt {
            self.state.session.lock().await.prompt.clone()
        }
    }

    fn last_view(seen: &[Response]) -> &View {
        seen.iter()
            .rev()
            .find_map(|r| match r {
                Ok(Success::View(view)) => Some(view),
                _ => None,
            })
            .expect("a view")
    }

    fn notices(seen: &[Response]) -> Vec<&str> {
        seen.iter()
            .filter_map(|r| match r {
                Ok(Success::Notice(text)) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn loaded(options: Options) -> Session {
        Session::loaded(
            transcript(),
            "dump.json".into(),
            vec![],
            Settings {
                options,
                ..Settings::default()
            },
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_loaded_prompt_goes_out_as_it_came_in() {
        let fake = FakeAnthropic::start([reply(
            &[Part::Text("Because the proposal was sound.")],
            "end_turn",
        )])
        .await;
        let original = transcript();
        let mut harness =
            Harness::new(loaded(Options::default()), &fake, Dump::Off);
        let seen = harness.say("Why did you vote?").await;

        let sent = &fake.requests()[0];
        let choice: tool::Choice =
            serde_json::from_value(sent["tool_choice"].clone()).unwrap();
        assert!(matches!(choice, tool::Choice::None), "{choice:?}");
        assert_eq!(
            sent["tools"],
            serde_json::to_value(&original.tools).unwrap()
        );
        assert_eq!(
            sent["system"],
            serde_json::to_value(&original.system).unwrap()
        );
        assert_eq!(sent["model"], "claude-haiku-4-5");
        let messages = sent["messages"].as_array().unwrap();
        for (i, message) in original.messages.iter().enumerate() {
            // The rolling breakpoint may mark a block; nothing else differs.
            let mut sent = messages[i].clone();
            strip_cache(&mut sent);
            assert_eq!(
                sent,
                serde_json::to_value(message).unwrap(),
                "message {i}"
            );
        }
        let tail = messages.last().unwrap()["content"].as_array().unwrap();
        assert_eq!(tail[0]["type"], "tool_result");
        assert_eq!(tail[0]["tool_use_id"], "toolu_dangling");
        assert_eq!(tail[0]["content"][0]["text"], CAUGHT);
        assert_eq!(tail[1]["text"], "Why did you vote?");

        let view = last_view(&seen);
        assert_eq!(view.hidden, 3);
        assert!(!serde_json::to_string(view).unwrap().contains("MEMORY"));
        assert_eq!(
            view.messages.last().unwrap().content.to_string(),
            "Because the proposal was sound."
        );
        assert_eq!(view.total.input_tokens, 100);
    }

    fn strip_cache(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.remove("cache_control");
                map.values_mut().for_each(strip_cache);
            }
            Value::Array(items) => items.iter_mut().for_each(strip_cache),
            _ => {}
        }
    }

    #[tokio::test]
    async fn under_auto_a_client_call_is_caught_and_the_model_goes_on() {
        let fake = FakeAnthropic::start([
            reply(
                &[
                    Part::Text("Let me vote again."),
                    Part::Call("toolu_new", "vote", json!({"vote": "no"})),
                ],
                "tool_use",
            ),
            reply(&[Part::Text("Done.")], "end_turn"),
        ])
        .await;
        let mut harness = Harness::new(
            loaded(Options {
                tool_choice: Some(tool::Choice::auto()),
                ..Options::default()
            }),
            &fake,
            Dump::Off,
        );
        harness.say("Go ahead, try the tool.").await;

        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["tool_choice"]["type"], "auto");
        let receipt =
            requests[1]["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(receipt["content"][0]["tool_use_id"], "toolu_new");
        assert_eq!(receipt["content"][0]["content"][0]["text"], CAUGHT);
        let prompt = harness.prompt().await;
        assert_eq!(
            prompt.messages.last().unwrap().content.to_string(),
            "Done."
        );
    }

    #[tokio::test]
    async fn a_forced_choice_files_once_per_beat() {
        let call = || {
            reply(
                &[Part::Call("toolu_f", "vote", json!({"vote": "yes"}))],
                "tool_use",
            )
        };
        let fake = FakeAnthropic::start([call(), call()]).await;
        let mut harness = Harness::new(
            loaded(Options {
                tool_choice: Some(tool::Choice::any()),
                ..Options::default()
            }),
            &fake,
            Dump::Off,
        );
        harness.say("File it.").await;
        assert_eq!(fake.requests().len(), 1);
        // Answered, so the next line has a legal seat.
        let prompt = harness.prompt().await;
        let last = prompt.messages.last().unwrap();
        assert_eq!(last.role, Role::User);
    }

    #[tokio::test]
    async fn the_round_cap_hands_back_with_a_notice() {
        let call = |id: &'static str| {
            reply(
                &[Part::Call(id, "vote", json!({"vote": "yes"}))],
                "tool_use",
            )
        };
        let fake =
            FakeAnthropic::start([call("toolu_1"), call("toolu_2")]).await;
        let session = Session::loaded(
            transcript(),
            "dump.json".into(),
            vec![],
            Settings {
                options: Options {
                    tool_choice: Some(tool::Choice::auto()),
                    ..Options::default()
                },
                max_tool_calls: 2,
                ..Settings::default()
            },
        )
        .unwrap();
        let mut harness = Harness::new(session, &fake, Dump::Off);
        let seen = harness.say("Vote twice.").await;
        assert_eq!(fake.requests().len(), 2);
        assert!(notices(&seen)
            .iter()
            .any(|n| n.contains("--max-tool-calls")));
    }

    /// Server tools run on Anthropic's side under `auto`: their call and
    /// result are seated exactly as streamed, and reach the view.
    #[tokio::test]
    async fn server_tool_blocks_are_seated_unaltered_and_shown() {
        let fake = FakeAnthropic::start([sse_from_jsonl(WEB_SEARCH)]).await;
        let mut harness = Harness::new(
            Session::fresh(Settings {
                options: Options {
                    tool_choice: Some(tool::Choice::auto()),
                    ..Options::default()
                },
                display: model::view::Display {
                    tool_calls: true,
                    ..Default::default()
                },
                ..Settings::default()
            }),
            &fake,
            Dump::Off,
        );
        let seen = harness.say("What's new?").await;

        // The reply as a plain client assembles the same fixture.
        let reference =
            FakeAnthropic::start([sse_from_jsonl(WEB_SEARCH)]).await;
        let mut partial = None;
        let events: Vec<_> = reference
            .client()
            .stream(&Prompt::default())
            .await
            .unwrap()
            .with_message_ip(&mut partial)
            .collect()
            .await;
        let assembled = events
            .into_iter()
            .find_map(|e| match e {
                Ok(misanthropic::stream::Event::Message { message }) => {
                    Some(message)
                }
                _ => None,
            })
            .unwrap();

        let prompt = harness.prompt().await;
        let mut seated =
            serde_json::to_value(prompt.messages.last().unwrap()).unwrap();
        strip_cache(&mut seated);
        let wanted =
            serde_json::to_value(Message::from(assembled.inner)).unwrap();
        assert_eq!(seated, wanted);
        let kinds: Vec<&str> = seated["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["type"].as_str().unwrap())
            .collect();
        assert!(kinds.contains(&"server_tool_use"));
        assert!(kinds.contains(&"web_search_tool_result"));

        let view = last_view(&seen);
        let shown = view.messages.last().unwrap();
        assert!(shown
            .content
            .iter()
            .any(|b| matches!(b, Block::ServerToolUse { .. })));
        assert!(shown
            .content
            .iter()
            .any(|b| matches!(b, Block::WebSearchToolResult { .. })));
    }

    use misanthropic::prompt::Message;

    #[tokio::test]
    async fn a_refusal_undoes_the_beat_and_says_so() {
        let fake =
            FakeAnthropic::start([reply(&[Part::Text("No.")], "refusal")])
                .await;
        let session = loaded(Options::default());
        let before = session.prompt.clone();
        let mut harness = Harness::new(session, &fake, Dump::Off);
        let seen = harness.say("Hello.").await;
        assert_eq!(harness.prompt().await, before);
        assert!(notices(&seen).iter().any(|n| n.contains("declined")));
    }

    #[tokio::test]
    async fn a_failed_request_undoes_the_beat_and_says_so() {
        let fake = FakeAnthropic::start(Vec::<String>::new()).await;
        let session = loaded(Options::default());
        let before = session.prompt.clone();
        let mut harness = Harness::new(session, &fake, Dump::Off);
        let seen = harness.say("Hello.").await;
        assert_eq!(harness.prompt().await, before);
        assert!(seen.iter().any(Result::is_err));
    }

    #[tokio::test]
    async fn dump_saves_after_every_exchange_and_loads_again() {
        let dir = std::env::temp_dir()
            .join(format!("chat-dump-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let fake = FakeAnthropic::start([
            reply(&[Part::Text("One.")], "end_turn"),
            reply(&[Part::Text("Two.")], "end_turn"),
        ])
        .await;
        let mut session = Session::fresh(Settings::default());
        let wiki = tool::McpServer::new("wiki", "https://mcp.example.com");
        session.prompt = session
            .prompt
            .add_tool(tool::McpToolset::new("wiki"))
            .add_mcp_server(wiki.authorization_token("t0ken".to_string()));
        let mut harness =
            Harness::new(session, &fake, Dump::On(Some(dir.join("talk"))));
        let path = harness.state.session.lock().await.dump().cloned().unwrap();
        assert!(path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("talk."));
        harness.say("First.").await;
        let first = load::read(&path).await.unwrap();
        assert_eq!(first.messages.len(), 2);
        harness.say("Second.").await;
        let second = load::read(&path).await.unwrap();
        let prompt = harness.prompt().await;
        assert_ne!(second, prompt, "the MCP token is not saved");
        assert_eq!(second.messages, prompt.messages);
        // Loaded again, the talk goes on without it, and says so.
        let session = Session::loaded(
            second.clone(),
            "talk".into(),
            vec![],
            Settings::default(),
        )
        .unwrap();
        let servers = session.prompt.mcp_servers.as_ref().unwrap();
        assert!(servers[0].authorization_token.is_none());
        let told = |note: &String| note.contains("\"wiki\" was not saved");
        assert!(session.view().banner.notes.iter().any(told));
        assert_eq!(second.messages.len(), 4);
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn a_drop_loads_through_the_same_rules_and_refuses_anything_else() {
        let fake = FakeAnthropic::start(Vec::<String>::new()).await;
        let mut harness =
            Harness::new(Session::fresh(Settings::default()), &fake, Dump::Off);

        let mut query = std::collections::HashMap::new();
        query.insert("name".to_string(), "tool_state.json".to_string());
        let (status, why) = load_prompt(
            State(harness.state.clone()),
            Query(query),
            Bytes::from_static(br#"{"name": "notes", "tools": {}}"#),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(why.contains("not a saved Prompt"), "{why}");

        let bytes = serde_json::to_vec_pretty(&transcript()).unwrap();
        let mut query = std::collections::HashMap::new();
        query.insert("name".to_string(), "agent.json".to_string());
        let (status, _) = load_prompt(
            State(harness.state.clone()),
            Query(query),
            Bytes::from(bytes),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let prompt = harness.prompt().await;
        assert!(matches!(prompt.tool_choice, Some(tool::Choice::None)));
        assert_eq!(prompt.tools, transcript().tools);
        let view = loop {
            let data = harness.events.recv().await.unwrap();
            let response: Response = serde_json::from_str(&data).unwrap();
            if let Ok(Success::View(view)) = response {
                break view;
            }
        };
        assert_eq!(view.banner.source.as_deref(), Some("agent.json"));
    }

    #[tokio::test]
    async fn the_download_is_the_whole_prompt() {
        let fake = FakeAnthropic::start(Vec::<String>::new()).await;
        let harness =
            Harness::new(loaded(Options::default()), &fake, Dump::Off);
        let response =
            download(State(harness.state.clone())).await.into_response();
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"dump.json\""
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let downloaded: Prompt = serde_json::from_slice(&body).unwrap();
        assert_eq!(downloaded, harness.prompt().await);
        assert!(String::from_utf8_lossy(&body).contains("MEMORY"));
    }

    /// Byte for byte drama_llama's receipt (upstream/dev
    /// `examples/chat.rs`, `CAUGHT`), copied here as a literal so a change
    /// on either side is caught.
    #[test]
    fn the_receipt_is_drama_llamas() {
        assert_eq!(
            CAUGHT,
            "Received. This transcript has been reseated for a post-run \
             interview: the tool's original backend is detached, and your \
             calls are read directly by the human interviewer."
        );
    }

    fn query(name: &str) -> Query<std::collections::HashMap<String, String>> {
        let mut query = std::collections::HashMap::new();
        query.insert("name".to_string(), name.to_string());
        Query(query)
    }

    /// The same prompt in other bytes (here compact, not pretty) cannot be
    /// shown to be what was recorded, so a drop of it is refused.
    #[tokio::test]
    async fn a_compact_drop_is_refused_as_altered() {
        let fake = FakeAnthropic::start(Vec::<String>::new()).await;
        let harness =
            Harness::new(Session::fresh(Settings::default()), &fake, Dump::Off);
        let compact = serde_json::to_vec(&transcript()).unwrap();
        let (status, why) = load_prompt(
            State(harness.state.clone()),
            query("agent.json"),
            Bytes::from(compact),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(why.contains("re-serialize"), "{why}");
    }

    /// A caught round, then a refusal: the beat is undone, and the dump
    /// rewritten to match, never left holding the caught round.
    #[tokio::test]
    async fn an_undone_beat_leaves_the_dump_as_the_session_is() {
        let dir = std::env::temp_dir()
            .join(format!("chat-undo-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let fake = FakeAnthropic::start([
            reply(
                &[Part::Call("toolu_u", "vote", json!({"vote": "no"}))],
                "tool_use",
            ),
            reply(&[Part::Text("No.")], "refusal"),
        ])
        .await;
        let session = loaded(Options {
            tool_choice: Some(tool::Choice::auto()),
            ..Options::default()
        });
        let before = session.prompt.clone();
        let mut harness =
            Harness::new(session, &fake, Dump::On(Some(dir.join("undo"))));
        let path = harness.state.session.lock().await.dump().cloned().unwrap();
        harness.say("Vote, then tell me why.").await;
        assert_eq!(fake.requests().len(), 2);
        let dumped = load::read(&path).await.unwrap();
        assert_eq!(dumped, before);
        assert_eq!(dumped, harness.prompt().await);
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_dump_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir()
            .join(format!("chat-mode-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let fake =
            FakeAnthropic::start([reply(&[Part::Text("Hi.")], "end_turn")])
                .await;
        let mut harness = Harness::new(
            Session::fresh(Settings::default()),
            &fake,
            Dump::On(Some(dir.join("private"))),
        );
        let path = harness.state.session.lock().await.dump().cloned().unwrap();
        harness.say("Hello.").await;
        let mode = tokio::fs::metadata(&path)
            .await
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    const PAUSE: &str = include_str!(
        "../../../misanthropic/test/data/server_tools/pause_turn.sse.stream.jsonl"
    );
    const RESUME: &str = include_str!(
        "../../../misanthropic/test/data/server_tools/pause_turn_resume.sse.stream.jsonl"
    );

    /// A paused turn is resumed in the same beat, without counting as a
    /// tool round: with a cap of one round, the resume still happens.
    #[tokio::test]
    async fn a_paused_turn_is_resumed_and_not_counted() {
        let fake = FakeAnthropic::start([
            sse_from_jsonl(PAUSE),
            sse_from_jsonl(RESUME),
        ])
        .await;
        let mut harness = Harness::new(
            Session::fresh(Settings {
                options: Options {
                    tool_choice: Some(tool::Choice::auto()),
                    ..Options::default()
                },
                max_tool_calls: 1,
                ..Settings::default()
            }),
            &fake,
            Dump::Off,
        );
        let seen = harness.say("Read those pages.").await;
        assert_eq!(fake.requests().len(), 2);
        assert!(notices(&seen).is_empty(), "{:?}", notices(&seen));
        let session = harness.state.session.lock().await;
        assert!(!session.paused_tail());
    }

    /// A loaded prompt that ends paused is resumed before anyone types.
    #[tokio::test]
    async fn a_loaded_paused_tail_is_resumed_first() {
        let reference = FakeAnthropic::start([sse_from_jsonl(PAUSE)]).await;
        let mut partial = None;
        let events: Vec<_> = reference
            .client()
            .stream(&Prompt::default())
            .await
            .unwrap()
            .with_message_ip(&mut partial)
            .collect()
            .await;
        let paused = events
            .into_iter()
            .find_map(|e| match e {
                Ok(stream::Event::Message { message }) => Some(message),
                _ => None,
            })
            .unwrap();
        let prompt = Prompt::default()
            .model("claude-haiku-5-5")
            .messages([
                Message::from((Role::User, "Read those pages.")),
                Message::from(paused.inner),
            ])
            .unwrap();
        let session = Session::loaded(
            prompt,
            "paused.json".into(),
            vec![],
            Settings::default(),
        )
        .unwrap();
        assert!(session.paused_tail());

        let fake = FakeAnthropic::start([sse_from_jsonl(RESUME)]).await;
        let harness = Harness::new(session, &fake, Dump::Off);
        for _ in 0..50 {
            if !harness.state.session.lock().await.paused_tail() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(fake.requests().len(), 1);
        assert!(!harness.state.session.lock().await.paused_tail());
    }

    /// A reply cut off by `max_tokens` is kept, and the person told.
    #[tokio::test]
    async fn a_clipped_reply_is_kept_with_a_notice() {
        let fake = FakeAnthropic::start([reply(
            &[Part::Text("Once upon a")],
            "max_tokens",
        )])
        .await;
        let mut harness =
            Harness::new(Session::fresh(Settings::default()), &fake, Dump::Off);
        let seen = harness.say("Tell me a story.").await;
        assert!(notices(&seen).iter().any(|n| n.contains("cut off")));
        let prompt = harness.prompt().await;
        assert_eq!(
            prompt.messages.last().unwrap().content.to_string(),
            "Once upon a"
        );
    }

    /// Without the display flags, the stream withholds thinking and tool
    /// input, and server results start as empty text.
    #[test]
    fn the_stream_withholds_what_the_flags_do_not_allow() {
        let off = model::view::Display::default();
        let thinking =
            stream::Event::content_block_delta(0, Delta::thought("private"));
        assert!(shown_event(off, &mut Shown::default(), thinking).is_none());
        let json = stream::Event::content_block_delta(
            1,
            Delta::Json {
                partial_json: "{}".into(),
            },
        );
        assert!(shown_event(off, &mut Shown::default(), json).is_none());
        let text = stream::Event::content_block_delta(
            2,
            Delta::Text { text: "hi".into() },
        );
        assert!(shown_event(off, &mut Shown::default(), text).is_some());

        let on = model::view::Display {
            thinking: true,
            tool_calls: true,
            ..Default::default()
        };
        let thinking =
            stream::Event::content_block_delta(0, Delta::thought("shown"));
        assert!(shown_event(on, &mut Shown::default(), thinking).is_some());

        // A withheld call keeps its place: the page sees an empty block at
        // the call's index, so the next block's index still lines up.
        let mut turn = Shown::default();
        let start = stream::Event::ContentBlockStart {
            index: 0,
            content_block: Block::from(""),
        };
        shown_event(off, &mut turn, start);
        let call = stream::Event::ToolUse {
            tool_use: tool::Use::new("vote", json!({})).with_id("toolu_w"),
        };
        match shown_event(off, &mut turn, call) {
            Some(stream::Event::ContentBlockStart {
                index,
                content_block,
            }) => {
                assert_eq!(index, 1);
                assert_eq!(content_block.to_string(), "");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(turn.blocks, 2);

        // Nor does the text of a block no one here knows pass for speech.
        let start = stream::Event::ContentBlockStart {
            index: 2,
            content_block: serde_json::from_value(
                json!({"type": "connector_text", "text": ""}),
            )
            .unwrap(),
        };
        let text = || {
            stream::Event::content_block_delta(
                2,
                Delta::Text { text: "hi".into() },
            )
        };
        assert!(shown_event(off, &mut turn, start).is_some());
        assert!(shown_event(off, &mut turn, text()).is_none());
        turn.unknown = None;
        assert!(shown_event(off, &mut turn, text()).is_some());
    }

    // --- The guard: Host, content type, origin, over a real socket. ---

    /// Serve the app on a free loopback port; its address.
    async fn serve() -> std::net::SocketAddr {
        let fake = FakeAnthropic::start(Vec::<String>::new()).await;
        let (state, worker) = super::state(
            Session::fresh(Settings::default()),
            fake.client(),
            Dump::Off,
            false,
        );
        tokio::spawn(worker.run());
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bound = listener.local_addr().unwrap();
        let origins: Vec<HeaderValue> = crate::guard::DEFAULT_ORIGINS
            .iter()
            .map(|o| HeaderValue::from_static(o))
            .collect();
        let app = app(state, Guard::new(bound), &origins);
        tokio::spawn(async move { axum::serve(listener, app).await });
        // Keep the fake alive as long as the test runs.
        std::mem::forget(fake);
        bound
    }

    /// One raw HTTP/1.1 request; the response head (status line and
    /// headers), lower-cased.
    async fn raw(addr: std::net::SocketAddr, request: String) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut buffer = vec![0u8; 8192];
        let n = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            socket.read(&mut buffer),
        )
        .await
        .unwrap()
        .unwrap();
        let text = String::from_utf8_lossy(&buffer[..n]).to_lowercase();
        text.split("\r\n\r\n")
            .next()
            .unwrap_or_default()
            .to_string()
    }

    fn post(host: &str, path: &str, kind: &str, body: &str) -> String {
        format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: \
             http://127.0.0.1:8080\r\nContent-Type: {kind}\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn only_the_frontends_origin_is_granted() {
        let addr = serve().await;
        let host = format!("127.0.0.1:{}", addr.port());
        let preflight = |origin: &str| {
            format!(
                "OPTIONS /prompt.json HTTP/1.1\r\nHost: {host}\r\nOrigin: \
                 {origin}\r\nAccess-Control-Request-Method: GET\r\n\
                 Connection: close\r\n\r\n"
            )
        };
        let evil = raw(addr, preflight("http://evil.example")).await;
        assert!(!evil.contains("access-control-allow-origin"), "{evil}");
        let ours = raw(addr, preflight("http://localhost:8080")).await;
        assert!(
            ours.contains("access-control-allow-origin: http://localhost:8080"),
            "{ours}"
        );
        let get = raw(
            addr,
            format!(
                "GET /prompt.json HTTP/1.1\r\nHost: {host}\r\nOrigin: \
                 http://evil.example\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert!(get.starts_with("http/1.1 200"), "{get}");
        assert!(!get.contains("access-control-allow-origin"), "{get}");
    }

    #[tokio::test]
    async fn a_post_that_is_not_json_is_refused() {
        let addr = serve().await;
        let host = format!("127.0.0.1:{}", addr.port());
        let body = serde_json::to_string(&UserMessage::from("hi")).unwrap();
        for path in ["/load?name=x.json", "/message"] {
            let plain = raw(addr, post(&host, path, "text/plain", &body)).await;
            assert!(plain.starts_with("http/1.1 415"), "{path}: {plain}");
        }
        let json =
            raw(addr, post(&host, "/message", "application/json", &body)).await;
        assert!(json.starts_with("http/1.1 202"), "{json}");
    }

    /// Past axum's own limit of 2 MB, as an attached PDF or a saved prompt
    /// can be.
    #[tokio::test]
    async fn a_large_body_is_read() {
        let addr = serve().await;
        let host = format!("127.0.0.1:{}", addr.port());
        let long = "x".repeat(3 << 20);
        let prompt = Prompt {
            system: Some(long.clone().into()),
            ..transcript()
        };
        for (path, body) in [
            ("/load", serde_json::to_string(&prompt).unwrap()),
            (
                "/message",
                serde_json::to_string(&UserMessage::from(long)).unwrap(),
            ),
        ] {
            let answer =
                raw(addr, post(&host, path, "application/json", &body)).await;
            // With langsan, a load is refused, but for its text (400).
            let read = ["200", "202", "400"].iter().any(|status| {
                answer.starts_with(&format!("http/1.1 {status}"))
            });
            assert!(read, "{path}: {answer}");
        }
    }

    #[tokio::test]
    async fn a_foreign_host_is_refused() {
        let addr = serve().await;
        let body = serde_json::to_string(&UserMessage::from("hi")).unwrap();
        let rebound = raw(
            addr,
            post(
                &format!("evil.example:{}", addr.port()),
                "/message",
                "application/json",
                &body,
            ),
        )
        .await;
        assert!(rebound.starts_with("http/1.1 421"), "{rebound}");
        let get = raw(
            addr,
            "GET /prompt.json HTTP/1.1\r\nHost: evil.example\r\n\
             Connection: close\r\n\r\n"
                .to_string(),
        )
        .await;
        assert!(get.starts_with("http/1.1 421"), "{get}");
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            let ok = raw(
                addr,
                format!(
                    "GET /prompt.json HTTP/1.1\r\nHost: {host}:{}\r\n\
                     Connection: close\r\n\r\n",
                    addr.port()
                ),
            )
            .await;
            assert!(ok.starts_with("http/1.1 200"), "{host}: {ok}");
        }
    }

    /// The page assembles the turn in progress from the forwarded events
    /// (`Prompt::handle_stream_event`), so they must apply cleanly, with
    /// the display flags on or off, through a server tool call and result.
    #[tokio::test]
    async fn the_forwarded_stream_applies_cleanly_on_the_page() {
        for tool_calls in [false, true] {
            let fake = FakeAnthropic::start([sse_from_jsonl(WEB_SEARCH)]).await;
            let mut harness = Harness::new(
                Session::fresh(Settings {
                    options: Options {
                        tool_choice: Some(tool::Choice::auto()),
                        ..Options::default()
                    },
                    display: model::view::Display {
                        tool_calls,
                        ..Default::default()
                    },
                    ..Settings::default()
                }),
                &fake,
                Dump::Off,
            );
            let seen = harness.say("What's new?").await;
            let mut page = Prompt::default()
                .messages([Message::from((Role::User, "What's new?"))])
                .unwrap();
            for response in seen {
                if let Ok(Success::Stream(event)) = response {
                    page.handle_stream_event(event).unwrap_or_else(|e| {
                        panic!("tool_calls={tool_calls}: {e}")
                    });
                }
            }
            let seated = harness.prompt().await;
            let page_blocks = page.messages.last().unwrap().content.len();
            let real_blocks = seated.messages.last().unwrap().content.len();
            assert_eq!(page_blocks, real_blocks, "tool_calls={tool_calls}");
        }
    }
}
