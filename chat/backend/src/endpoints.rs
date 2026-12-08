//! The HTTP side: the browser's endpoints, and the worker that runs the
//! conversation one beat at a time.
//!
//! - `GET /events`: server-sent events. The current [`View`] on connect,
//!   then every change and every stream event of a turn in progress.
//! - `POST /message`: a [`UserMessage`] to seat. Queued; beats run in order.
//! - `POST /load?name=…`: a saved [`Prompt`] as the body, set up exactly as
//!   `--load` would (see [`crate::load`]). Refused with 400 and the reason.
//! - `GET /prompt.json`: the whole prompt, as a download. The page links it
//!   for Save, so it never holds or renders more than the [`View`].
//!
//! [`View`]: model::view::View
//! [`Prompt`]: misanthropic::Prompt

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{header, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    routing::{get, post},
    Json, Router,
};
use futures::{pin_mut, Stream, StreamExt};
use misanthropic::{prompt::UserMessage, stream::FilterExt};
use model::response::{Error, Response, Success};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex};
use tokio_stream::wrappers::{
    errors::BroadcastStreamRecvError, BroadcastStream,
};

use crate::{
    load,
    session::{Reply, Session, Settings},
};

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
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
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

/// The routes over `state`, independent of how the server is hosted and of
/// where the worker's [`misanthropic::Client`] sends its requests (tests
/// point it at a local fake).
pub fn app(state: AppState) -> Router {
    use axum::http::Method;
    // The page is served by `dx serve` on another port.
    let cors = tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::Any)
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE]);
    Router::new()
        .route("/events", get(events))
        .route("/message", post(message))
        .route("/load", post(load_prompt))
        .route("/prompt.json", get(download))
        .layer(cors)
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

impl Worker {
    /// Run jobs until every sender is gone.
    pub async fn run(mut self) {
        while let Some(job) = self.jobs.recv().await {
            match job {
                Job::User(message) => self.beat(message).await,
                Job::Load { prompt, name, done } => {
                    let result = self.load(prompt, name).await;
                    // The browser may have gone; the load stands either way.
                    let _ = done.send(result);
                }
            }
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

    /// Save the transcript, if `--dump`.
    async fn dump(&self) {
        let (path, json) = {
            let session = self.session.lock().await;
            let Some(path) = session.dump().cloned() else {
                return;
            };
            (path, serde_json::to_string_pretty(&session.prompt))
        };
        let result = match json {
            Ok(json) => tokio::fs::write(&path, json)
                .await
                .map_err(|e| e.to_string()),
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

    /// Seat `message` and run the model until it stops calling tools, the
    /// round cap is reached, or a forced choice has filed once. On any
    /// failure the whole beat is undone and the person told why.
    async fn beat(&mut self, message: UserMessage) {
        if self.log_content {
            log::debug!("user: {}", message.content);
        }
        let checkpoint = {
            let mut session = self.session.lock().await;
            let checkpoint = session.checkpoint();
            if let Err(e) = session.seat_user(message) {
                drop(session);
                self.send(Err(Error::TurnOrder {
                    message: e.to_string(),
                }));
                return;
            }
            checkpoint
        };
        self.send_view().await;

        let (max_rounds, forced) = {
            let session = self.session.lock().await;
            (session.settings().max_tool_calls, session.forced())
        };
        let mut rounds = 0usize;
        loop {
            let prompt = self.session.lock().await.prompt.clone();
            let reply = match self.complete(&prompt).await {
                Ok(reply) => reply,
                Err(error) => {
                    log::error!("{error}");
                    self.session.lock().await.restore(checkpoint);
                    self.send(Err(error));
                    self.send_view().await;
                    return;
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
                    return;
                }
            };
            match outcome {
                Reply::Dropped(why) => {
                    log::warn!("dropped a turn: {why}");
                    self.session.lock().await.restore(checkpoint);
                    self.send(Ok(Success::Notice(why)));
                    self.send_view().await;
                    return;
                }
                Reply::Done => {
                    self.dump().await;
                    self.send_view().await;
                    return;
                }
                Reply::Caught(n) => {
                    log::info!("caught {n} tool call(s) with the receipt");
                }
                Reply::Paused => {
                    log::info!("a server tool paused the turn; resuming")
                }
            }
            self.dump().await;
            self.send_view().await;
            rounds += 1;
            if forced {
                // A forced choice never goes quiet on its own: one filing
                // per beat, then back to the person.
                return;
            }
            if rounds >= max_rounds {
                self.send(Ok(Success::Notice(format!(
                    "The tool budget ({max_rounds} rounds, --max-tool-calls) \
                     ran out; it's your turn."
                ))));
                return;
            }
        }
    }

    /// One streamed request, forwarded event by event, assembled.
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
        let mut partial = None;
        let stream = stream.with_message_ip(&mut partial);
        pin_mut!(stream);
        let mut assembled = None;
        while let Some(event) = stream.next().await {
            let event = event.map_err(|e| Error::Stream {
                message: e.to_string(),
            })?;
            if let misanthropic::stream::Event::Message { message } = &event {
                assembled = Some(message.clone());
            }
            self.send(Ok(Success::Stream(event)));
        }
        assembled.ok_or_else(|| Error::Stream {
            message: "the stream ended before the message did".into(),
        })
    }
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
        assert_eq!(sent["tool_choice"], json!({"type": "none"}));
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
        let mut harness = Harness::new(
            Session::fresh(Settings::default()),
            &fake,
            Dump::On(Some(dir.join("talk"))),
        );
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
        assert_eq!(second, harness.prompt().await);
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
}
