//! A fake Anthropic Messages endpoint for offline tests: a local axum server
//! that answers each `POST /v1/messages` with the next recorded SSE fixture
//! and keeps every request body it received, in order.
//!
//! Point a real [`misanthropic::Client`] at [`FakeAnthropic::url`] with
//! [`Client::base_url`](misanthropic::Client::base_url) and the whole HTTP
//! path runs: serialization, the SSE parse, stream assembly. Nothing leaves
//! the machine.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use axum::{
    extract::State,
    http::{header, StatusCode},
    response::IntoResponse,
    routing::post,
    Json, Router,
};

/// What the fake has been given to say and what it has heard.
#[derive(Default)]
struct Script {
    /// Raw SSE bodies, served one per request, oldest first.
    replies: VecDeque<String>,
    /// Every request body, in arrival order.
    requests: Vec<serde_json::Value>,
}

/// A running fake. Dropping it leaves the server task to die with the test's
/// runtime.
pub struct FakeAnthropic {
    url: String,
    script: Arc<Mutex<Script>>,
}

impl FakeAnthropic {
    /// Serve `replies` (raw SSE, as captured under `misanthropic/test/data`),
    /// one per request, on a free local port.
    ///
    /// Each reply is served ending in the blank line that dispatches an SSE
    /// event: some fixtures were saved without it, and a parser on the wire
    /// (unlike the line-tuple replay in `stream::tests::mock_stream`) would
    /// otherwise never deliver their last event, `message_stop`.
    pub async fn start<S: Into<String>>(
        replies: impl IntoIterator<Item = S>,
    ) -> Self {
        let script = Arc::new(Mutex::new(Script {
            replies: replies
                .into_iter()
                .map(|sse| {
                    let sse: String = sse.into();
                    format!("{}\n\n", sse.trim_end_matches('\n'))
                })
                .collect(),
            requests: Vec::new(),
        }));
        let app = Router::new()
            .route("/v1/messages", post(messages))
            .with_state(script.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a local port");
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { url, script }
    }

    /// The base URL to hand to `Client::base_url`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// A [`misanthropic::Client`] aimed at this fake, with a dummy key.
    pub fn client(&self) -> misanthropic::Client {
        misanthropic::Client::new("x".repeat(108))
            .expect("a well-formed dummy key")
            .base_url(self.url())
            .expect("a valid base URL")
    }

    /// The request bodies received so far, in order.
    pub fn requests(&self) -> Vec<serde_json::Value> {
        self.script.lock().unwrap().requests.clone()
    }
}

/// A wrapped `*.sse.stream.jsonl` fixture (one `{"Ok": <event>}` per line,
/// see `misanthropic/test/data/README.md`) as the raw SSE it was captured
/// from, each event's payload byte for byte.
pub fn sse_from_jsonl(jsonl: &str) -> String {
    jsonl
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let payload = line
                .trim_end()
                .strip_prefix(r#"{"Ok":"#)
                .and_then(|rest| rest.strip_suffix('}'))
                .expect("an {\"Ok\": …} line")
                .trim_end();
            let kind: serde_json::Value =
                serde_json::from_str(payload).expect("an event");
            format!(
                "event: {}\ndata: {payload}\n\n",
                kind["type"].as_str().unwrap()
            )
        })
        .collect()
}

/// A block of a [`reply`].
pub enum Part<'a> {
    /// Text, streamed in one delta.
    Text(&'a str),
    /// A client tool call: id, name, input.
    Call(&'a str, &'a str, serde_json::Value),
}

/// A synthetic SSE reply with `parts`, stopping for `stop`, shaped as the
/// API streams one (input JSON arrives as `input_json_delta`).
pub fn reply(parts: &[Part], stop: &str) -> String {
    let event = |value: serde_json::Value| {
        format!(
            "event: {}\ndata: {value}\n\n",
            value["type"].as_str().unwrap()
        )
    };
    let mut sse = event(serde_json::json!({
        "type": "message_start",
        "message": {
            "id": "msg_fake", "type": "message", "role": "assistant",
            "model": "claude-haiku-5-5", "content": [],
            "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 100, "output_tokens": 1,
                      "cache_creation_input_tokens": 0,
                      "cache_read_input_tokens": 0},
        },
    }));
    for (index, part) in parts.iter().enumerate() {
        let (start, delta) = match part {
            Part::Text(text) => (
                serde_json::json!({"type": "text", "text": ""}),
                serde_json::json!({"type": "text_delta", "text": text}),
            ),
            Part::Call(id, name, input) => (
                serde_json::json!({"type": "tool_use", "id": id,
                                   "name": name, "input": {}}),
                serde_json::json!({"type": "input_json_delta",
                                   "partial_json": input.to_string()}),
            ),
        };
        sse += &event(serde_json::json!({"type": "content_block_start",
                                         "index": index,
                                         "content_block": start}));
        sse += &event(serde_json::json!({"type": "content_block_delta",
                                         "index": index, "delta": delta}));
        sse += &event(serde_json::json!({"type": "content_block_stop",
                                         "index": index}));
    }
    sse += &event(serde_json::json!({
        "type": "message_delta",
        "delta": {"stop_reason": stop, "stop_sequence": null},
        "usage": {"output_tokens": 20},
    }));
    sse += &event(serde_json::json!({"type": "message_stop"}));
    sse
}

/// `POST /v1/messages`: record the body, answer with the next fixture. An
/// exhausted script is a 500 naming the request, so a test that sends one
/// request too many fails loudly instead of hanging.
async fn messages(
    State(script): State<Arc<Mutex<Script>>>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    let mut script = script.lock().unwrap();
    script.requests.push(body);
    match script.replies.pop_front() {
        Some(sse) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/event-stream")],
            sse,
        )
            .into_response(),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "fake Anthropic: no reply scripted for request {}",
                script.requests.len()
            ),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;
    use misanthropic::{
        prompt::message::{Block, Role},
        stream::FilterExt,
        Prompt,
    };

    use super::*;

    const THINKING: &str =
        include_str!("../../../misanthropic/test/data/thinking.sse.stream.txt");

    /// The real `Client` streams a recorded reply from the fake, assembles
    /// it (signed thought included), and the fake saw the request as sent.
    #[tokio::test]
    async fn client_streams_a_recorded_reply() {
        let fake = FakeAnthropic::start([THINKING]).await;
        let prompt = Prompt::default()
            .add_message((Role::User, "What is 27 * 453?"))
            .unwrap();

        let mut message = None;
        let stream = fake
            .client()
            .stream(&prompt)
            .await
            .expect("the fake answers")
            .with_message_ip(&mut message);
        let events: Vec<_> = stream.collect().await;
        assert!(!events.is_empty(), "no events");
        assert!(events.iter().all(Result::is_ok), "{events:?}");

        let message = events
            .into_iter()
            .find_map(|event| match event {
                Ok(misanthropic::stream::Event::Message { message }) => {
                    Some(message)
                }
                _ => None,
            })
            .expect("an assembled message");
        let content = &message.inner.content;
        assert!(matches!(
            &content[0],
            Block::Thought { signature, .. } if signature.starts_with("EqQB")
        ));
        assert_eq!(content[1].to_string(), "27 * 453 = 12,231");

        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["stream"], true);
        assert_eq!(
            requests[0]["messages"][0]["content"][0]["text"],
            "What is 27 * 453?"
        );
    }

    /// One request too many is an error the caller sees, not a hang.
    #[tokio::test]
    async fn an_exhausted_script_is_an_error() {
        let fake = FakeAnthropic::start(Vec::<String>::new()).await;
        let prompt = Prompt::default()
            .add_message((Role::User, "Hello"))
            .unwrap();
        match fake.client().stream(&prompt).await {
            Err(_) => {}
            Ok(stream) => {
                let events: Vec<_> = stream.collect().await;
                assert!(events.iter().any(Result::is_err), "{events:?}");
            }
        }
        assert_eq!(fake.requests().len(), 1);
    }
}
