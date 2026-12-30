//! Offline tests of [`Client`]'s HTTP path: a local [`wiremock`] server stands
//! in for the API (via [`Client::base_url`]) and replays captured wire
//! fixtures, so request building, headers, error mapping, and SSE parsing
//! run on every commit without a key. The live suite still guards the wire
//! itself; this guards everything between it and the caller.
#![cfg(all(feature = "client", feature = "batch"))]

use futures::{StreamExt, TryStreamExt};
use misanthropic::{
    Beta, CachedPrompt, Client, Key, Prompt, Transport,
    batch::{Batch, BatchResult, Id, Meta, Pending, Stats, Status},
    client::{AnthropicError, Error},
    files::{self, Upload},
    key::Token,
    page::{Query, TokenQuery},
    prompt::{SkillSource, message::Role},
    skills::{self, Files},
    stream::FilterExt,
    tool::McpServer,
};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{
        body_partial_json, header, method, path, query_param,
        query_param_is_missing,
    },
};

/// Keys are validated only for length.
const KEY_LEN: usize = 108;

fn key() -> String {
    "k".repeat(KEY_LEN)
}

const MESSAGE: &str =
    include_str!("../test/data/system_after_server_tool.response.json");
const THINKING_SSE: &str = include_str!("../test/data/thinking.sse.stream.txt");

const BATCH_ID: &str = "msgbatch_013Zva2CMHLNnXjNJJKqJ2EF";

/// A server, and a [`Client`] pointed at it.
async fn setup() -> (MockServer, Client) {
    let server = MockServer::start().await;
    let client = Client::new(key()).unwrap().base_url(server.uri()).unwrap();
    (server, client)
}

fn prompt() -> Prompt {
    Prompt::default().add_message((Role::User, "Hi")).unwrap()
}

/// The JSON body of the `n`th request the server received.
async fn sent(server: &MockServer, n: usize) -> Value {
    let requests: Vec<Request> = server.received_requests().await.unwrap();
    serde_json::from_slice(&requests[n].body).unwrap()
}

/// An Anthropic error body, as the API wraps it.
fn error_body(kind: &str, message: &str) -> Value {
    json!({ "type": "error", "error": { "type": kind, "message": message } })
}

fn batch_meta(status: &str, results_url: Option<String>) -> Value {
    json!({
        "id": BATCH_ID,
        "type": "message_batch",
        "processing_status": status,
        "request_counts": {
            "processing": 0,
            "succeeded": 1,
            "errored": 1,
            "canceled": 0,
            "expired": 0
        },
        "ended_at": null,
        "created_at": "2024-08-20T18:37:24.100435Z",
        "expires_at": "2024-08-21T18:37:24.100435Z",
        "archived_at": null,
        "cancel_initiated_at": null,
        "results_url": results_url,
    })
}

#[tokio::test]
async fn message_replays_captured_response() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", key().as_str()))
        .and(header("anthropic-version", "2023-06-01"))
        .and(header("content-type", "application/json"))
        .and(body_partial_json(json!({ "stream": false })))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .expect(1)
        .mount(&server)
        .await;

    let message = client.message(prompt()).await.unwrap();

    assert_eq!(message.id, "msg_01MrmMsHowupXYxTKoBoqs9e");
    assert!(message.to_string().contains("httpbin.org/anything/1"));
    assert_eq!(
        sent(&server, 0).await["messages"][0]["content"][0]["text"],
        "Hi"
    );
}

#[tokio::test]
async fn beta_header_rides_every_request() {
    let (server, client) = setup().await;
    let client = client
        .beta("zeta-2026-01-01")
        .beta(Beta::InterleavedThinking)
        .beta("zeta-2026-01-01");
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .expect(1)
        .mount(&server)
        .await;

    client.message(prompt()).await.unwrap();

    // Read the header as it was sent (wiremock's `header` matcher splits a
    // value at commas): one header, the flags once each, in a fixed order.
    let requests = server.received_requests().await.unwrap();
    let sent: Vec<_> = requests[0]
        .headers
        .get_all("anthropic-beta")
        .iter()
        .collect();
    assert_eq!(sent, ["interleaved-thinking-2025-05-14,zeta-2026-01-01"]);
}

#[tokio::test]
async fn no_beta_header_without_a_flag() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .expect(1)
        .mount(&server)
        .await;

    client.message(prompt()).await.unwrap();

    let requests = server.received_requests().await.unwrap();
    assert!(!requests[0].headers.contains_key("anthropic-beta"));
}

/// `template` with the headers captured from the API (2026-12-23).
fn with_headers(template: ResponseTemplate) -> ResponseTemplate {
    include_str!("../test/data/headers/message.headers")
        .lines()
        .map(|line| line.split_once(": ").unwrap())
        .fold(template, |t, (name, value)| t.insert_header(name, value))
}

/// The headers of a response are on the message, and only there: it equals,
/// and serializes as, the same message without them.
#[tokio::test]
async fn a_message_has_the_meta_of_its_response() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(with_headers(
            ResponseTemplate::new(200).set_body_string(MESSAGE),
        ))
        .mount(&server)
        .await;

    // Through `Transport`, as `Chat` sees it.
    let message = Transport::send(&client, &prompt()).await.unwrap();

    let meta = message.meta();
    assert_eq!(
        meta.request_id.as_deref(),
        Some("req_011CZkZCu8hGbp5mYRQgUmz9")
    );
    assert_eq!(meta.rate_limits.requests.unwrap().remaining, 49);
    let bare: misanthropic::response::Message =
        serde_json::from_str(MESSAGE).unwrap();
    assert_eq!(bare.meta(), &misanthropic::response::Meta::default());
    assert_eq!(
        serde_json::to_value(&message).unwrap(),
        serde_json::to_value(&bare).unwrap()
    );
}

/// A stream has them before its first event, and so does the message that
/// is assembled from it.
#[tokio::test]
async fn a_stream_has_the_meta_of_its_response() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(with_headers(
            ResponseTemplate::new(200).set_body_string(THINKING_SSE),
        ))
        .mount(&server)
        .await;

    let stream = client.stream(prompt()).await.unwrap();
    let meta = stream.meta().clone();
    assert_eq!(meta.rate_limits.output_tokens.unwrap().limit, 10_000);

    let events: Vec<_> = stream.with_message().try_collect().await.unwrap();
    let message = events
        .into_iter()
        .find_map(|event| match event {
            misanthropic::stream::Event::Message { message } => Some(message),
            _ => None,
        })
        .unwrap();
    assert_eq!(message.meta(), &meta);
}

/// An access token goes in `Authorization` and never in `x-api-key`; an API
/// key the other way about, before and after the client's key is swapped.
#[tokio::test]
async fn a_bearer_token_has_its_own_header() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .expect(2)
        .mount(&server)
        .await;

    client.message(prompt()).await.unwrap();
    let mut client = client;
    client.credential = Key::bearer("sk-ant-oat01-fake".into()).unwrap().into();
    client.message(prompt()).await.unwrap();

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].headers["x-api-key"], key());
    assert!(!requests[0].headers.contains_key("authorization"));
    assert_eq!(
        requests[1].headers["authorization"],
        "Bearer sk-ant-oat01-fake"
    );
    assert!(!requests[1].headers.contains_key("x-api-key"));
}

/// Both ids ride every request, a clone for one customer leaves the client
/// it came from alone, and neither is sent unasked.
#[tokio::test]
async fn workspace_and_user_profile_headers() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .expect(3)
        .mount(&server)
        .await;

    client.message(prompt()).await.unwrap();
    let client = client.workspace_id("wrkspc_1");
    let customer = client.clone().user_profile_id("uprof_1");
    customer.message(prompt()).await.unwrap();
    client.message(prompt()).await.unwrap();

    let requests = server.received_requests().await.unwrap();
    let sent = |name: &str| -> Vec<Option<&str>> {
        requests
            .iter()
            .map(|r| r.headers.get(name).map(|v| v.to_str().unwrap()))
            .collect()
    };
    assert_eq!(
        sent("anthropic-workspace-id"),
        [None, Some("wrkspc_1"), Some("wrkspc_1")]
    );
    assert_eq!(
        sent("anthropic-user-profile-id"),
        [None, Some("uprof_1"), None]
    );
}

/// An id that no header can hold (read from a file with its newline, say)
/// is an error, not a panic, and nothing is sent.
#[tokio::test]
async fn an_id_that_is_not_a_header_value_is_an_error() {
    let (server, client) = setup().await;
    let client = client.workspace_id("wrkspc_1\n");
    assert!(matches!(
        client.message(prompt()).await.unwrap_err(),
        Error::HTTP(e) if e.is_builder()
    ));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn stream_replays_captured_sse() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(body_partial_json(json!({ "stream": true })))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(THINKING_SSE),
        )
        .expect(1)
        .mount(&server)
        .await;

    let stream = client.stream(prompt()).await.unwrap();
    let text: String = stream.text().try_collect().await.unwrap();

    assert_eq!(text, "27 * 453 = 12,231");
}

#[tokio::test]
async fn request_follows_the_prompts_stream_flag() {
    let (server, client) = setup().await;
    Mock::given(body_partial_json(json!({ "stream": true })))
        .respond_with(ResponseTemplate::new(200).set_body_string(THINKING_SSE))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .mount(&server)
        .await;

    let streaming = prompt().stream();
    assert!(matches!(
        client.request(&streaming).await.unwrap(),
        misanthropic::Response::Stream { .. }
    ));
    assert!(matches!(
        client.request(prompt()).await.unwrap(),
        misanthropic::Response::Message { .. }
    ));
}

/// An event over the limit ends the stream in an error that names it, for
/// whatever reads the stream, and in that error only.
#[tokio::test]
async fn an_event_over_the_limit_ends_the_stream() {
    use misanthropic::stream::Error;

    const LIMIT: usize = 1024;
    let (server, client) = setup().await;
    let (start, _) = THINKING_SSE.split_once("\n\n").unwrap();
    let body = format!("{start}\n\ndata: {}", "x".repeat(LIMIT));
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let client = client.buffer_limit(LIMIT);

    let events: Vec<_> = client.stream(prompt()).await.unwrap().collect().await;
    let [Ok(_), Err(error @ Error::TooLong { error: long })] = &events[..]
    else {
        panic!("{events:?}");
    };
    assert_eq!(long.limit, LIMIT);
    let says = "limit of 1024 bytes, which `Client::buffer_limit` sets";
    assert!(error.to_string().contains(says), "{error}");

    let text = client.stream(prompt()).await.unwrap().text();
    let text: Result<String, _> = text.try_collect().await;
    assert!(matches!(text, Err(Error::TooLong { .. })), "{text:?}");
}

#[tokio::test]
async fn rate_limit_carries_retry_after() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "7")
                .set_body_json(error_body("rate_limit_error", "slow down")),
        )
        .mount(&server)
        .await;

    let err = client.message(prompt()).await.unwrap_err();

    let Error::Anthropic(err) = err else {
        panic!("expected an Anthropic error, got {err:?}");
    };
    assert_eq!(err.retry_after(), Some(std::time::Duration::from_secs(7)));
    assert!(matches!(err, AnthropicError::RateLimit { .. }));
}

#[tokio::test]
async fn overloaded_without_retry_after() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(529)
                .set_body_json(error_body("overloaded_error", "busy")),
        )
        .mount(&server)
        .await;

    let Err(err) = client.stream(prompt()).await else {
        panic!("expected an error");
    };

    assert!(matches!(
        err,
        Error::Anthropic(AnthropicError::Overloaded { .. })
    ));
    assert_eq!(err.retry_after(), None);
}

#[tokio::test]
async fn unknown_error_type_keeps_http_status() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(418)
                .set_body_json(error_body("teapot_error", "short and stout")),
        )
        .mount(&server)
        .await;

    let Error::Anthropic(err) = client.message(prompt()).await.unwrap_err()
    else {
        panic!("expected an Anthropic error");
    };

    assert_eq!(err.status().map(u16::from), Some(418));
    assert!(err.to_string().contains("teapot_error: short and stout"));
}

#[tokio::test]
async fn non_json_error_body_is_surfaced() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(503)
                .set_body_string("<html>Service Unavailable</html>"),
        )
        .mount(&server)
        .await;

    let err = client.message(prompt()).await.unwrap_err();

    match err {
        Error::NonJsonResponse { status, body, .. } => {
            assert_eq!(status, 503);
            assert_eq!(body, "<html>Service Unavailable</html>");
        }
        other => panic!("expected NonJsonResponse, got {other:?}"),
    }
}

#[tokio::test]
async fn unparseable_ok_body_is_a_parse_error() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"nope\""))
        .mount(&server)
        .await;

    assert!(matches!(
        client.message(prompt()).await.unwrap_err(),
        Error::Parse(_)
    ));
}

#[tokio::test]
async fn models_lists_and_maps_errors() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(query_param("limit", "1000"))
        .and(header("x-api-key", key().as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{
                "type": "model",
                "id": "claude-haiku-4-5",
                "display_name": "Claude Haiku 4.5",
                "created_at": "2025-10-01T00:00:00Z"
            }],
            "has_more": false
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    let models = client.models().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].display_name, "Claude Haiku 4.5");

    // Through `Transport`, too — the chat driver's view of a `Client`.
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let err = Transport::<Prompt>::models(&client).await.unwrap_err();
    assert!(matches!(err, Error::Parse(_)));

    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(error_body("authentication_error", "bad key")),
        )
        .mount(&server)
        .await;
    assert!(matches!(
        Transport::<CachedPrompt>::models(&client)
            .await
            .unwrap_err(),
        Error::Anthropic(AnthropicError::Authentication { .. })
    ));
}

/// `models` follows `has_more`, and gives one whole list. The first page is
/// as captured (`limit=2`).
#[tokio::test]
async fn models_collects_every_page() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(query_param("limit", "1000"))
        .and(query_param("after_id", "claude-opus-5-6"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{
                "type": "model",
                "id": "claude-haiku-4-5",
                "display_name": "Claude Haiku 4.5",
                "created_at": "2025-10-01T00:00:00Z"
            }],
            "has_more": false,
            "first_id": "claude-haiku-4-5",
            "last_id": "claude-haiku-4-5"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(query_param("limit", "1000"))
        .and(query_param_is_missing("after_id"))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/models/list_beta.response.json"
        )))
        .expect(1)
        .mount(&server)
        .await;

    let models = client.models().await.unwrap();

    let ids: Vec<_> = models.iter().map(|info| info.id.name()).collect();
    assert_eq!(
        ids,
        ["claude-sonnet-5-6", "claude-opus-5-6", "claude-haiku-4-5"]
    );
    assert!(!models.has_more);
    assert_eq!(models.first_id.as_deref(), Some("claude-sonnet-5-6"));
    assert_eq!(models.last_id.as_deref(), Some("claude-haiku-4-5"));
}

/// The filter goes along to the next page, with the limit. (The account the
/// fixtures came from has no retired model: the list was empty, and left out
/// both ids.)
#[tokio::test]
async fn models_page_filters_by_lifecycle() {
    use misanthropic::model::{self, Lifecycle};

    let (server, client) = setup().await;
    Mock::given(query_param("lifecycle[]", "retired"))
        .and(query_param("limit", "2"))
        .and(query_param("after_id", "claude-opus-5-6"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"{"data":[],"has_more":false}"#),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(query_param("lifecycle[]", "retired"))
        .and(query_param("limit", "2"))
        .and(query_param_is_missing("after_id"))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/models/list_beta.response.json"
        )))
        .expect(1)
        .mount(&server)
        .await;

    let query = model::Query::default()
        .lifecycle(Lifecycle::Retired)
        .limit(2);
    let first = client.models_page(query.clone()).await.unwrap();
    let query = query.next(&first).unwrap();
    let last = client.models_page(query.clone()).await.unwrap();
    assert!(last.is_empty());
    assert_eq!(query.next(&last), None);
}

#[tokio::test]
async fn transport_send_is_a_message() {
    let (server, client) = setup().await;
    Mock::given(body_partial_json(json!({ "stream": false })))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .expect(2)
        .mount(&server)
        .await;

    let prompt = prompt();
    let plain = Transport::send(&client, &prompt).await.unwrap();
    let cached = CachedPrompt::from(prompt);
    let cached = Transport::send(&client, &cached).await.unwrap();

    assert_eq!(plain.id, cached.id);
}

/// Captured live 2026-12-22 (Haiku 4.5): API version 2026-10-21 answers
/// `temperature`, even at 1.0, and `top_k` with a 400 ("temperature: Extra
/// inputs are not permitted"). So a client on it refuses the request before
/// sending it, a message, a stream or a batch, and says which parameter
/// and which version. Nothing is stripped, and nothing reaches the server.
#[tokio::test]
async fn the_latest_version_refuses_sampling_parameters_unsent() {
    let (server, client) = setup().await;
    let client = client.api_version(misanthropic::ApiVersion::LATEST);
    let refused = |error: Error, parameter: &str| {
        let Error::RemovedParameter(removed) = &error else {
            panic!("expected RemovedParameter, got {error:?}");
        };
        assert_eq!(removed.parameter, parameter);
        assert_eq!(removed.version, misanthropic::ApiVersion::LATEST);
        let said = error.to_string();
        assert!(said.contains("2026-10-21"), "{said}");
        assert!(said.contains("not sent"), "{said}");
    };

    let message = client.message(prompt().temperature(1.0)).await;
    refused(message.unwrap_err(), "temperature");
    let stream = client.stream(prompt().top_p(0.9)).await;
    refused(stream.err().unwrap(), "top_p");
    let k = std::num::NonZeroU16::new(40).unwrap();
    let batch = client.batch([prompt(), prompt().top_k(k)]).await;
    refused(batch.err().unwrap(), "top_k");

    assert!(server.received_requests().await.unwrap().is_empty());
}

/// The default version sends the sampling parameters.
#[tokio::test]
async fn the_default_version_sends_sampling_parameters() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .expect(1)
        .mount(&server)
        .await;

    client.message(prompt().temperature(0.5)).await.unwrap();

    assert_eq!(sent(&server, 0).await["temperature"], 0.5);
}

#[tokio::test]
async fn count_tokens_strips_generation_fields() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages/count_tokens"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "input_tokens": 42 })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let prompt = prompt()
        .temperature(0.5)
        .container("container_1")
        .diagnostics("msg_1")
        .fallback_credit_token("token")
        .stream();
    assert_eq!(client.count_tokens(&prompt).await.unwrap(), 42);

    let body = sent(&server, 0).await;
    let body = body.as_object().unwrap();
    assert!(body.contains_key("messages"));
    for field in [
        "max_tokens",
        "temperature",
        "stream",
        "container",
        "diagnostics",
        "fallback_credit_token",
    ] {
        assert!(!body.contains_key(field), "{field} reached count_tokens");
    }
}

/// Captured live 2026-12-23, with a context edit in the request: the count
/// from before it is kept, and the response's headers with it.
#[tokio::test]
async fn count_tokens_keeps_the_original_count_and_the_meta() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("request-id", "req_1")
                .set_body_string(include_str!(
                    "../test/data/count_tokens/context_management.response.json"
                )),
        )
        .mount(&server)
        .await;

    let count = client.count_tokens(prompt()).await.unwrap();
    assert_eq!(count.context_management.unwrap().original_input_tokens, 8);
    assert_eq!(count.meta().request_id.as_deref(), Some("req_1"));
}

#[tokio::test]
async fn count_tokens_reports_a_bad_body() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "tokens": 42 })),
        )
        .mount(&server)
        .await;

    assert!(matches!(
        client.count_tokens(prompt()).await.unwrap_err(),
        Error::Parse(_)
    ));
}

/// An MCP server's token is in every request the client sends, though not in
/// a prompt that anything else serializes.
#[tokio::test]
async fn every_request_has_the_mcp_token() {
    const TOKEN: &str = "not-a-real-token";

    let (server, client) = setup().await;
    // Any answer will do.
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_string("{}"))
        .mount(&server)
        .await;
    let url = format!("{}/raw", server.uri());

    let send = async |prompt: Prompt| {
        let batch = client.tagged_batch([("a", prompt.clone())]).await;
        [
            client.message(&prompt).await.err(),
            client
                .message(CachedPrompt::from(prompt.clone()))
                .await
                .err(),
            client.stream(&prompt).await.err(),
            client.request(&prompt).await.err(),
            client.request_custom(&prompt, &url).await.err(),
            // As a `Chat` does.
            Transport::send(&client, &prompt).await.err(),
            client.count_tokens(&prompt).await.err(),
            client.batch([prompt.clone(), prompt.clone()]).await.err(),
            batch.err(),
            client.post(&url, &prompt).await.err(),
            client.post_raw(&url, &prompt).await.err(),
        ]
    };
    let wiki = || McpServer::new("wiki", "https://mcp.example.com/mcp");
    let with = |token: Token| {
        prompt().add_mcp_server(wiki().authorization_token(token))
    };

    let prompt = with(Token::new(TOKEN.into()));
    let sends = send(prompt.clone()).await.len();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), sends);
    for request in requests {
        let body = String::from_utf8_lossy(&request.body);
        assert!(body.contains(TOKEN), "{}: {body}", request.url);
        assert!(!body.contains(Token::REDACTED), "{}: {body}", request.url);
    }

    // Saved and loaded, it has lost the token, and says so.
    let saved = serde_json::to_string(&prompt).unwrap();
    assert!(!saved.contains(TOKEN));
    let loaded: Prompt = serde_json::from_str(&saved).unwrap();
    // So does one that was serialized by the caller.
    let json = client.message(serde_json::to_value(&prompt).unwrap()).await;
    for error in send(loaded).await.into_iter().chain([json.err()]) {
        let Some(Error::McpTokenLeftOut { server }) = error else {
            panic!("{error:?}");
        };
        assert_eq!(server, "wiki");
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), sends, "nothing more was sent");

    // Unless it was to be kept.
    let kept = with(Token::new(TOKEN.into()).serialized());
    let kept = serde_json::to_string(&kept).unwrap();
    let loaded: Prompt = serde_json::from_str(&kept).unwrap();
    client.message(&loaded).await.unwrap_err();
    assert!(sent(&server, sends).await.to_string().contains(TOKEN));
}

#[tokio::test]
async fn batch_submit_poll_and_collect() {
    let (server, client) = setup().await;
    let results_url =
        format!("{}/v1/messages/batches/{BATCH_ID}/results", server.uri());

    // Submit.
    Mock::given(method("POST"))
        // No trailing slash: the API answers one with a 307, and the whole
        // batch is uploaded a second time (captured 2026-12-23).
        .and(path("/v1/messages/batches"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(batch_meta("in_progress", None)),
        )
        .expect(2)
        .mount(&server)
        .await;

    let pending = client
        .tagged_batch([(Id::default(), prompt()), (Id::default(), prompt())])
        .await
        .unwrap();
    assert!(matches!(pending.status(), Status::InProgress));
    let submitted = sent(&server, 0).await;
    assert_eq!(submitted["requests"].as_array().unwrap().len(), 2);

    // Untagged submission takes the same path.
    client.batch([prompt()]).await.unwrap();

    // Poll: still in progress.
    Mock::given(method("GET"))
        .and(path(format!("/v1/messages/batches/{BATCH_ID}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(batch_meta("in_progress", None)),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    // Saved, and loaded by another process.
    let saved = serde_json::to_string(&pending).unwrap();
    let pending: Pending<Prompt> = serde_json::from_str(&saved).unwrap();
    let Ok(Batch::Pending(pending)) = client.batch_poll(pending).await else {
        panic!("expected the batch to still be pending");
    };

    // Poll: ended, with results — one success, one error, one line for an
    // id we never sent (dropped), and one garbage line (skipped).
    Mock::given(method("GET"))
        .and(path(format!("/v1/messages/batches/{BATCH_ID}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(batch_meta("ended", Some(results_url))),
        )
        .mount(&server)
        .await;
    let ids: Vec<_> =
        pending.prompts().into_iter().map(|(id, _)| *id).collect();
    let jsonl = [
        json!({
            "custom_id": ids[0].to_string(),
            "result": {
                "type": "succeeded",
                "message": serde_json::from_str::<Value>(MESSAGE).unwrap(),
            }
        }),
        json!({
            "custom_id": ids[1].to_string(),
            "result": {
                "type": "errored",
                "error": error_body("invalid_request_error", "too long"),
            }
        }),
        json!({
            "custom_id": "00000000-0000-0000-0000-000000000000",
            "result": { "type": "canceled" }
        }),
    ]
    .iter()
    .map(Value::to_string)
    .chain(["not json".to_string()])
    .collect::<Vec<_>>()
    .join("\n");
    Mock::given(method("GET"))
        .and(path(format!("/v1/messages/batches/{BATCH_ID}/results")))
        .respond_with(ResponseTemplate::new(200).set_body_string(jsonl))
        .mount(&server)
        .await;

    let Ok(Batch::Ready(mut ready)) = client.batch_poll(pending).await else {
        panic!("expected the batch to be ready");
    };
    assert_eq!(ready.remove_ok().len(), 1);
    assert_eq!(ready.remove_errors().len(), 1);
    assert_eq!(ready.iter().count(), 0);
}

#[tokio::test]
async fn batch_poll_failure_hands_the_batch_back() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(batch_meta("in_progress", None)),
        )
        .mount(&server)
        .await;
    let pending = client.batch([prompt()]).await.unwrap();

    // A gateway error first, then a body that isn't a batch.
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(502).set_body_string("Bad Gateway"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let Err(err) = client.batch_poll(pending).await else {
        panic!("expected the poll to fail");
    };
    assert!(matches!(
        err.client_error,
        Error::NonJsonResponse { status: 502, .. }
    ));

    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .mount(&server)
        .await;
    let Err(err) = client.batch_poll(err.into_pending()).await else {
        panic!("expected the poll to fail");
    };
    let (err, pending) = err.decompose();
    assert!(matches!(err, Error::Parse(_)));
    assert_eq!(pending.meta().id.as_str(), BATCH_ID);
}

#[tokio::test]
async fn batch_submit_error_is_mapped() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(400)
                .set_body_json(error_body("invalid_request_error", "empty")),
        )
        .mount(&server)
        .await;

    assert!(matches!(
        client.batch(Vec::<Prompt>::new()).await.unwrap_err(),
        Error::Anthropic(AnthropicError::InvalidRequest { .. })
    ));
}

/// The batches the captured fixtures are of.
const BATCH_A: &str = "msgbatch_01PymXrtqp8xDhJt4E9bAEVw";
const BATCH_B: &str = "msgbatch_01AP2MpwQYM3MVXYMsL1teLe";

/// `GET /v1/messages/batches?limit=1&after_id=<B>`: one older batch, A, and
/// more behind it.
const LIST_AFTER: &str =
    include_str!("../test/data/batches/list_after.response.json");
/// `…&before_id=<A>`: B, the newest.
const LIST_BEFORE: &str =
    include_str!("../test/data/batches/list_before.response.json");
const LIST_EMPTY: &str =
    include_str!("../test/data/batches/list_empty.response.json");

/// `batches` walks the pages by `after_id`, with the pages the API sent, and
/// fetches one only when the last is read.
#[tokio::test]
async fn batches_streams_every_page() {
    let (server, client) = setup().await;
    let page = |body: &str| ResponseTemplate::new(200).set_body_string(body);
    Mock::given(method("GET"))
        .and(path("/v1/messages/batches"))
        .and(query_param("limit", "100"))
        .and(query_param("after_id", BATCH_A))
        .respond_with(page(LIST_EMPTY))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/messages/batches"))
        .and(query_param("limit", "100"))
        .respond_with(page(LIST_AFTER))
        .mount(&server)
        .await;

    let mut batches = client.batches();
    assert_eq!(
        batches.try_next().await.unwrap().unwrap().id.as_str(),
        BATCH_A
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert!(batches.try_next().await.unwrap().is_none());
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

/// A failed page ends the stream with its error, after what came before it.
#[tokio::test]
async fn batches_surfaces_a_failed_page() {
    let (server, client) = setup().await;
    Mock::given(query_param("after_id", BATCH_A))
        .respond_with(
            ResponseTemplate::new(529)
                .set_body_json(error_body("overloaded_error", "busy")),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(LIST_AFTER))
        .mount(&server)
        .await;

    let mut batches = client.batches();
    assert!(batches.try_next().await.unwrap().is_some());
    assert!(matches!(
        batches.try_next().await.unwrap_err(),
        Error::Anthropic(AnthropicError::Overloaded { .. })
    ));
    assert!(batches.try_next().await.unwrap().is_none());
}

#[tokio::test]
async fn batches_page_pages_both_ways() {
    let (server, client) = setup().await;
    Mock::given(path("/v1/messages/batches"))
        .and(query_param("limit", "1"))
        .and(query_param("before_id", BATCH_A))
        .respond_with(ResponseTemplate::new(200).set_body_string(LIST_BEFORE))
        .expect(1)
        .mount(&server)
        .await;

    let query = Query::default().limit(1).before(BATCH_A);
    let page = client.batches_page(query).await.unwrap();
    assert_eq!(page[0].id.as_str(), BATCH_B);
    assert!(page.previous().is_none());
}

/// Cancel, retrieve, results and delete, each with the id taken from what
/// the caller has at hand, and replaying what the API answered.
#[tokio::test]
async fn batch_cancel_retrieve_results_and_delete() {
    let (server, client) = setup().await;
    let ok = |body: &str| ResponseTemplate::new(200).set_body_string(body);
    Mock::given(method("POST"))
        .and(path(format!("/v1/messages/batches/{BATCH_B}/cancel")))
        .and(header("content-length", "0"))
        .and(header("x-api-key", key().as_str()))
        .respond_with(ok(include_str!(
            "../test/data/batches/cancel.response.json"
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/messages/batches/{BATCH_B}")))
        .respond_with(ok(include_str!(
            "../test/data/batches/retrieve_canceled.response.json"
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/messages/batches/{BATCH_B}/results")))
        .respond_with(ok(include_str!(
            "../test/data/batches/results_canceled.jsonl"
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("/v1/messages/batches/{BATCH_A}")))
        .and(header("x-api-key", key().as_str()))
        .respond_with(ok(include_str!(
            "../test/data/batches/delete.response.json"
        )))
        .expect(1)
        .mount(&server)
        .await;

    // By a batch in hand…
    let pending = Pending::new([(Id::default(), prompt())], Meta::new(BATCH_B));
    let meta = client.batch_cancel(&pending).await.unwrap();
    assert!(matches!(meta.status, Status::Canceling));

    // …its metadata…
    let meta = client.batch_meta(&meta).await.unwrap();
    assert!(matches!(meta.status, Status::Ended));
    assert_eq!(meta.stats.canceled, 2);
    let results = client.batch_results(&meta).await.unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.values().all(BatchResult::is_canceled));

    // …or a bare id.
    assert_eq!(
        client.batch_delete(BATCH_A).await.unwrap().id.as_str(),
        BATCH_A
    );
}

/// What the API says to each at the wrong time, and to `batch_results` a
/// line that is not one of ours.
#[tokio::test]
async fn batch_endpoints_map_errors() {
    let (server, client) = setup().await;
    let error = |status, body: &str| {
        ResponseTemplate::new(status).set_body_string(body)
    };
    Mock::given(method("POST"))
        .respond_with(error(
            400,
            include_str!("../test/data/batches/cancel_ended.error.json"),
        ))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .respond_with(error(
            400,
            include_str!("../test/data/batches/delete_in_progress.error.json"),
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(error(
            404,
            include_str!("../test/data/batches/results_early.error.json"),
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let foreign = r#"{"custom_id":"my-id","result":{"type":"expired"}}"#;
    Mock::given(method("GET"))
        .respond_with(error(200, foreign))
        .mount(&server)
        .await;

    assert!(matches!(
        client.batch_cancel(BATCH_B).await.unwrap_err(),
        Error::Anthropic(AnthropicError::InvalidRequest { .. })
    ));
    assert!(matches!(
        client.batch_delete(BATCH_B).await.unwrap_err(),
        Error::Anthropic(AnthropicError::InvalidRequest { .. })
    ));
    assert!(matches!(
        client.batch_results(BATCH_B).await.unwrap_err(),
        Error::Anthropic(AnthropicError::NotFound { .. })
    ));
    // A batch another tool submitted, under ids of its own.
    let results = client.batch_results(BATCH_B).await.unwrap();
    let id: Id = "my-id".parse().unwrap();
    assert!(matches!(results[&id], BatchResult::Expired));
}

/// An id the API would refuse the whole batch for is refused here.
#[tokio::test]
async fn a_batch_with_a_bad_id_is_not_sent() {
    let (server, client) = setup().await;
    for ids in [["a", "has space"], ["a", "a"]] {
        let tagged = client.tagged_batch(ids.map(|id| (id, prompt())));
        let Err(error) = tagged.await else {
            panic!("{ids:?} was sent");
        };
        assert!(matches!(error, Error::PromptId(_)), "{error}");
        assert_eq!(serde_json::to_value(&error).unwrap()["type"], "prompt_id");
    }
    // A prompt's id is never part of a URL; the batch's own is, and has other
    // rules: `..` would name another endpoint, a space is only escaped.
    let error = client.batch_results("..").await.unwrap_err();
    assert!(matches!(error, Error::InvalidInput { .. }), "{error}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// A batch picked up from its saved prompts and id polls like the original,
/// here to the end the API reported and the results it sent.
#[tokio::test]
async fn a_saved_batch_is_picked_up_again() {
    let (server, client) = setup().await;
    let results_url =
        format!("{}/v1/messages/batches/{BATCH_ID}/results", server.uri());
    Mock::given(path(format!("/v1/messages/batches/{BATCH_ID}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(batch_meta("ended", Some(results_url))),
        )
        .mount(&server)
        .await;
    Mock::given(path(format!("/v1/messages/batches/{BATCH_ID}/results")))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/batches/results.jsonl"
        )))
        .mount(&server)
        .await;

    let ids = ["1", "2"].map(|n| {
        let id = format!("00000000-0000-4000-8000-00000000000{n}");
        id.parse::<Id>().unwrap()
    });
    let meta = client.batch_meta(BATCH_ID).await.unwrap();
    let pending = Pending::new(ids.map(|id| (id, prompt())), meta);
    let Batch::Ready(ready) = client.batch_poll(pending).await.unwrap() else {
        panic!("expected the batch to be ready");
    };
    assert_eq!(ready.iter_ok().count(), 1);
    assert_eq!(ready.iter_errors().count(), 1);
}

/// An ended batch with no results URL (the reference allows a `null`, e.g.
/// once archived) is an error with the batch in it, not `Pending` forever.
#[tokio::test]
async fn an_ended_batch_without_results_is_an_error() {
    let (server, client) = setup().await;
    Mock::given(path(format!("/v1/messages/batches/{BATCH_ID}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(batch_meta("ended", None)),
        )
        .mount(&server)
        .await;

    let pending =
        Pending::new([(Id::default(), prompt())], Meta::new(BATCH_ID));
    let Err(error) = client.batch_poll(pending).await else {
        panic!("expected an error");
    };
    assert!(matches!(
        &error.client_error,
        Error::NoBatchResults { id } if id.as_str() == BATCH_ID
    ));
    let pending = error.into_pending();
    assert!(pending.is_done());
    assert_eq!(pending.prompts().len(), 1);
}

/// The types a downstream test mocks can be built outside the crate.
#[test]
fn payloads_have_constructors() {
    use misanthropic::{
        Id, ModelInfo,
        model::{Lifecycle, Line, Models},
        response::{
            CacheCreation, Container, OutputTokensDetails, ServerToolUsage,
            StopDetails, StopReason, TokenCounts, Usage,
        },
        stream::MessageDelta,
    };

    let models: Models = [ModelInfo::new(Id::Opus45, "Claude Opus 4.5")
        .line(Line::Opus)
        .lifecycle(Lifecycle::Deprecated)
        .max_tokens(64_000)]
    .into_iter()
    .collect();
    assert_eq!(models[0].max_tokens, 64_000);

    let stats = Stats::default().succeeded(1);
    let meta = Meta::new(BATCH_ID).status(Status::Ended).stats(stats);
    assert_eq!(meta.stats.succeeded, 1);

    let usage = Usage::from(
        TokenCounts::new(1, 2)
            .cache_creation_input_tokens(3)
            .cache_creation(
                CacheCreation::default().ephemeral_5m_input_tokens(3),
            )
            .cache_read_input_tokens(4)
            .output_tokens_details(OutputTokensDetails::new(1))
            .server_tool_use(ServerToolUsage::default().web_search_requests(5)),
    )
    .service_tier("batch")
    .speed(misanthropic::prompt::Speed::Standard);
    assert_eq!(
        usage.server_tool_use.unwrap().web_search_requests,
        usage.input_tokens + usage.cache_read_input_tokens.unwrap()
    );

    let delta = MessageDelta::default()
        .stop_reason(StopReason::Refusal)
        .stop_details(StopDetails::default().category("bio"))
        .container(Container::new("container_1", "2026-12-23T00:00:00Z"));
    assert!(delta.stop_details.unwrap().category.is_some());
}

/// The struct variants the API sends are `#[non_exhaustive]`, so a mock
/// outside the crate builds them by constructor.
#[test]
fn result_variants_have_constructors() {
    use misanthropic::{
        prompt::{
            Citation,
            message::{
                BashCodeExecutionOutput,
                BashCodeExecutionResultContent as Bash, CodeExecutionOutput,
                CodeExecutionResultContent as Code, DocumentSource,
                FetchedDocument,
                TextEditorCodeExecutionResultContent as Editor, ToolReference,
                ToolSearchToolResultContent as Search,
                WebFetchToolResultContent as Fetch,
            },
        },
        response::{CacheMissReason, KnownCacheMissReason as Miss},
    };

    let page = FetchedDocument::new(DocumentSource::from_text("Hi."));
    let output = CodeExecutionOutput::new("file_1");
    let bash_output = BashCodeExecutionOutput::new("file_1");
    let unavailable = || Some("Try later.".into());
    let wire = |value: Value| value["type"].as_str().unwrap().to_owned();
    let types = [
        json!(Code::result("1", "", 0, vec![output], None)),
        json!(Code::encrypted("c3ludGhldGlj", "", 0, vec![])),
        json!(Code::error("unavailable", unavailable())),
        json!(Bash::result("1", "", 0, vec![bash_output])),
        json!(Bash::error("unavailable", unavailable())),
        json!(Editor::view("text", "a", Some(1), Some(1), Some(1))),
        json!(Editor::create(false)),
        json!(Editor::str_replace((1, 1), (1, 1), ["-a", "+b"])),
        json!(Editor::error("file_not_found", None)),
        json!(Fetch::result("https://a.example", page, None)),
        json!(Fetch::error("unavailable")),
        json!(Search::results([ToolReference::new("lookup")])),
        json!(Search::error("unavailable", None)),
        json!(Citation::char_location("a", 0, None, None, 0..1)),
        json!(Citation::page_location("a", 0, None, None, 1..2)),
        json!(Citation::content_block_location(
            "a",
            0,
            Some("T".into()),
            Some("file_1".into()),
            0..1
        )),
        json!(Citation::web_search_result_location(
            "a",
            None,
            "https://a.example",
            "c3ludGhldGlj"
        )),
        json!(Citation::search_result_location(
            "a",
            "kb://1",
            None,
            0,
            0..1
        )),
        json!(Miss::model_changed(1)),
        json!(Miss::system_changed(1)),
        json!(Miss::tools_changed(1)),
        json!(Miss::messages_changed(1)),
    ]
    .map(wire);
    assert_eq!(
        types,
        [
            "code_execution_result",
            "encrypted_code_execution_result",
            "code_execution_tool_result_error",
            "bash_code_execution_result",
            "bash_code_execution_tool_result_error",
            "text_editor_code_execution_view_result",
            "text_editor_code_execution_create_result",
            "text_editor_code_execution_str_replace_result",
            "text_editor_code_execution_tool_result_error",
            "web_fetch_result",
            "web_fetch_tool_result_error",
            "tool_search_tool_search_result",
            "tool_search_tool_result_error",
            "char_location",
            "page_location",
            "content_block_location",
            "web_search_result_location",
            "search_result_location",
            "model_changed",
            "system_changed",
            "tools_changed",
            "messages_changed",
        ]
    );
    let missed = CacheMissReason::from(Miss::tools_changed(7));
    assert_eq!(missed.missed_input_tokens(), Some(7));
}

/// So are those of context management, fallbacks and resumption.
#[test]
fn newer_payloads_have_constructors() {
    use misanthropic::{
        Id,
        prompt::{
            FallbackTrigger,
            message::{AssistantMessage, Block, Content},
        },
        response::{
            AppliedEdit, BindingMismatch, ContextManagement, IncompleteBlock,
            InputTransformation, Iteration, IterationKind,
            KnownInputTransformation as Transformed, Message, RefusalCategory,
            ResumptionStatus, StopDetails, StopReason, TokenCounts, Usage,
        },
        stream::{Delta, Event, MessageDelta},
    };

    let details = StopDetails::default()
        .kind(StopReason::MaxTokens)
        .recommended_model(Id::Opus5)
        .fallback_credit("dG9rZW4=", false)
        .resumption(ResumptionStatus::available("dG9rZW4="));
    let counts = TokenCounts::new(1, 2);
    let usage = Usage::from(counts).iterations([
        Iteration::new(IterationKind::Message, counts).model(Id::Opus56),
        Iteration::new(IterationKind::FallbackMessage, counts).model(Id::Opus5),
    ]);
    let dropped = InputTransformation::from(Transformed::thinking_dropped(
        "messages.1.content.0",
        BindingMismatch::Prefix,
    ));
    let content = vec![
        Block::compaction("So far."),
        Block::fallback(
            Id::Opus56,
            Id::Opus5,
            FallbackTrigger::refusal(RefusalCategory::Bio),
        ),
    ];
    let message =
        Message::builder(Id::Opus5, AssistantMessage::from(Content(content)))
            .stop_reason(StopReason::MaxTokens)
            .stop_details(Box::new(details))
            .usage(usage)
            .incomplete_content(vec![IncompleteBlock::text("An ind")])
            .context_management(Box::new(ContextManagement::new([
                AppliedEdit::clear_tool_uses(2, 100),
                AppliedEdit::clear_thinking(1, 10),
            ])))
            .input_transformations(vec![dropped])
            .build();
    assert!(message.used_fallback());
    assert!(message.resumption_token().is_some());
    assert_eq!(message.usage.billed().input_tokens, 2);
    let back: Message =
        serde_json::from_value(serde_json::to_value(&message).unwrap())
            .unwrap();
    assert!(matches!(
        back.stop_details.unwrap().kind,
        Some(StopReason::MaxTokens)
    ));

    let types = [
        Event::content_block_delta(0, Delta::compaction("So far.")),
        Event::content_block_stop(0),
        Event::message_delta(MessageDelta::default(), Usage::from(counts)),
    ]
    .map(|event| json!(event)["type"].as_str().unwrap().to_owned());
    assert_eq!(
        types,
        ["content_block_delta", "content_block_stop", "message_delta"]
    );
}

/// Captured 2026-12-23: the id is a path segment, the list's `limit` stays
/// off, and an unknown model is a `NotFound`.
#[tokio::test]
async fn model_retrieves_one() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/models/claude-haiku-4-5"))
        .and(query_param_is_missing("limit"))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/models/retrieve.response.json"
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/v1/models/claude-nope"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(error_body(
                "not_found_error",
                "model: claude-nope",
            )),
        )
        .mount(&server)
        .await;

    let info = client.model("claude-haiku-4-5").await.unwrap();
    assert_eq!(info.display_name, "Claude Haiku 4.5");
    assert!(matches!(
        client.model("claude-nope").await.unwrap_err(),
        Error::Anthropic(AnthropicError::NotFound { .. })
    ));
}

const FILE: &str = include_str!("../test/data/files/uploaded.json");
const FILE_ID: &str = "file_01MFPKZ7xm9g7JUdzV7HuHQH";

/// The multipart body a file goes up in: its own content type (the client's
/// default is JSON), the file part, and the expiry as a text part.
#[tokio::test]
async fn upload_file_sends_a_form() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/v1/files"))
        .and(header("x-api-key", key().as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(FILE))
        .expect(2)
        .mount(&server)
        .await;

    let upload = Upload::new("zorblax.txt", "Purple sky.")
        .media_type("text/plain")
        .expires_in(std::time::Duration::from_secs(3600));
    let file = client.upload_file(upload).await.unwrap();
    assert_eq!(file.id.as_str(), FILE_ID);
    client.upload_file(("a.bin", vec![0, 159])).await.unwrap();

    let requests = server.received_requests().await.unwrap();
    for request in &requests {
        let types: Vec<_> =
            request.headers.get_all("content-type").iter().collect();
        assert_eq!(types.len(), 1, "{types:?}");
        let sent = types[0].to_str().unwrap();
        assert!(sent.starts_with("multipart/form-data; boundary="), "{sent}");
    }
    let form = String::from_utf8(requests[0].body.clone()).unwrap();
    for part in [
        "name=\"file\"; filename=\"zorblax.txt\"",
        "Content-Type: text/plain",
        "Purple sky.",
        "name=\"expires_in_seconds\"\r\n\r\n3600",
    ] {
        assert!(form.contains(part), "no {part:?} in {form}");
    }
    // With no media type set, none is claimed: the API detects it.
    let form = String::from_utf8_lossy(&requests[1].body);
    assert!(!form.contains("Content-Type"), "{form}");
    assert!(!form.contains("expires_in_seconds"), "{form}");

    // An invalid media type is an error, not a panic, and sends nothing.
    let bad = Upload::new("a", "b").media_type("not a type");
    assert!(matches!(
        client.upload_file(bad).await.unwrap_err(),
        Error::HTTP(_)
    ));
}

#[tokio::test]
async fn files_walks_every_page() {
    let (server, client) = setup().await;
    let page = |next: Option<&str>| {
        json!({
            "data": [serde_json::from_str::<Value>(FILE).unwrap()],
            "next_page": next,
        })
    };
    Mock::given(method("GET"))
        .and(path("/v1/files"))
        .and(query_param("page", "page_2"))
        .and(query_param("limit", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(None)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/files"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(page(Some("page_2"))),
        )
        .mount(&server)
        .await;

    let files: Vec<_> = client.files().try_collect().await.unwrap();
    assert_eq!(files.len(), 2);

    let first = client.files_page(files::Query::default()).await.unwrap();
    assert_eq!(first.next_page.as_deref(), Some("page_2"));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.last().unwrap().url.query(), None);
}

#[tokio::test]
async fn files_by_id_filters_and_never_lists_everything() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/files"))
        .and(query_param("ids[]", FILE_ID))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(format!(r#"{{"data":[{FILE}]}}"#)),
        )
        .expect(1)
        .mount(&server)
        .await;

    assert_eq!(client.files_by_id([FILE_ID]).await.unwrap().len(), 1);
    // No ids would be no filter, so nothing is asked.
    let none = client.files_by_id(Vec::<String>::new()).await.unwrap();
    assert!(none.is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn one_file_is_found_downloaded_and_deleted() {
    let (server, client) = setup().await;
    let url = format!("/v1/files/{FILE_ID}");
    Mock::given(method("GET"))
        .and(path(url.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_string(FILE))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{url}/content")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes([0, 159, 146]))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{url}/content")))
        .respond_with(ResponseTemplate::new(400).set_body_string(include_str!(
            "../test/data/files/not_downloadable.error.json"
        )))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(url))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(include_str!(
                "../test/data/files/deleted.json"
            )),
        )
        .mount(&server)
        .await;

    let file = client.file(FILE_ID).await.unwrap();
    assert_eq!(client.download_file(&file).await.unwrap(), [0, 159, 146]);
    let Error::Anthropic(AnthropicError::InvalidRequest { message, .. }) =
        client.download_file(&file).await.unwrap_err()
    else {
        panic!("expected the API's refusal");
    };
    assert!(message.contains("not downloadable"), "{message}");
    assert_eq!(client.delete_file(&file).await.unwrap().id, file.id);

    // An id that is sent is one path segment, slashes and all.
    client.file("../models").await.unwrap_err();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.last().unwrap().url.path(), "/v1/files/..%2Fmodels");
}

/// The endpoint takes no `thread`. A new one's request is whole, and counted;
/// a continuation's is not, and refused.
#[tokio::test]
async fn a_thread_is_counted_whole_or_not_at_all() {
    let (server, client) = setup().await;
    Mock::given(path("/v1/messages/count_tokens"))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/count_tokens/plain.response.json"
        )))
        .mount(&server)
        .await;
    let conversation = prompt()
        .add_message((Role::Assistant, "Hi."))
        .unwrap()
        .add_message((Role::User, "Bye."))
        .unwrap();
    let count = client.count_tokens(conversation.on_thread(None)).await;
    assert_eq!(count.unwrap(), 8);
    let body = sent(&server, 0).await;
    assert_eq!(body.get("thread"), None);
    assert_eq!(body["messages"].as_array().unwrap().len(), 3);

    let continued = conversation.on_thread(Some("msg_1".into()));
    let error = client.count_tokens(continued).await.unwrap_err();
    assert!(matches!(error, Error::InvalidInput { .. }), "{error:?}");
    assert!(error.to_string().contains("full conversation"), "{error}");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_lost_thread_is_replayed_in_full() {
    let (server, client) = setup().await;
    let client = client.beta(Beta::MessageThreads);
    let responses = [
        (
            200,
            include_str!("../test/data/threads/create.response.json"),
        ),
        (
            404,
            include_str!("../test/data/threads/not_found.error.json"),
        ),
        (
            200,
            include_str!("../test/data/threads/continue.response.json"),
        ),
    ];
    for (status, body) in responses {
        Mock::given(method("POST"))
            .and(header("anthropic-beta", "message-threads-2026-08-12"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }

    let mut conversation = prompt().system("Be brief.");
    let reply = client.message(conversation.on_thread(None)).await.unwrap();
    let thread = reply.thread();
    conversation.push_message(reply).unwrap();
    conversation
        .push_message((Role::User, "What is my word?"))
        .unwrap();

    let error = client
        .message(conversation.on_thread(thread))
        .await
        .unwrap_err();
    assert!(error.thread_lost(), "{error}");
    client.message(conversation.on_thread(None)).await.unwrap();

    let continued = sent(&server, 1).await;
    assert_eq!(continued["messages"].as_array().unwrap().len(), 1);
    assert_eq!(continued["thread"]["type"], "continue");
    assert_eq!(continued.get("system"), None);
    let replayed = sent(&server, 2).await;
    assert_eq!(replayed["messages"].as_array().unwrap().len(), 3);
    assert_eq!(replayed["thread"], json!({ "type": "create" }));
    assert!(replayed.get("system").is_some());
}

const SKILL: &str = include_str!("../test/data/skills/created.json");
const SKILL_ID: &str = "skill_016zdDusPD2XdFTfADxB7uW6";
const SKILL_VERSION: &str = include_str!("../test/data/skills/version.json");
const SKILL_VERSION_ID: &str = "skver_013bu3PJT2ZTDP4p7WJ3LwBd";

/// Both uploads: every file a `files[]` part named by its path, and the label
/// on a new skill only.
#[tokio::test]
async fn skill_uploads_send_forms() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/v1/skills"))
        .and(header("x-api-key", key().as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(SKILL))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/skills/{SKILL_ID}/versions")))
        .respond_with(ResponseTemplate::new(200).set_body_string(SKILL_VERSION))
        .expect(1)
        .mount(&server)
        .await;

    let files = Files::from([("SKILL.md", "Florp."), ("lib/a.py", "pass")]);
    let upload = files.clone().display_name("Zorblax greeting");
    let skill = client.create_skill(upload).await.unwrap();
    assert_eq!(skill.id.as_str(), SKILL_ID);
    let version = client.create_skill_version(&skill, files).await.unwrap();
    assert_eq!(version.id.as_str(), SKILL_VERSION_ID);

    let requests = server.received_requests().await.unwrap();
    for request in &requests {
        let types: Vec<_> =
            request.headers.get_all("content-type").iter().collect();
        assert_eq!(types.len(), 1, "{types:?}");
        let sent = types[0].to_str().unwrap();
        assert!(sent.starts_with("multipart/form-data; boundary="), "{sent}");
        let form = String::from_utf8(request.body.clone()).unwrap();
        for part in [
            "name=\"files[]\"; filename=\"SKILL.md\"\r\n\r\nFlorp.",
            "name=\"files[]\"; filename=\"lib/a.py\"\r\n\r\npass",
        ] {
            assert!(form.contains(part), "no {part:?} in {form}");
        }
    }
    let label = "name=\"display_name\"\r\n\r\nZorblax greeting";
    let has_label =
        |n: usize| String::from_utf8_lossy(&requests[n].body).contains(label);
    assert!(has_label(0) && !has_label(1));
}

/// Under their directory, as the API documents, one added later included.
#[tokio::test]
async fn skill_files_go_up_under_their_directory() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(SKILL))
        .mount(&server)
        .await;

    let files = Files::from(("SKILL.md", "Florp."))
        .directory("greeting")
        .file(".env.example", "KEY=");
    client.create_skill(files).await.unwrap();

    let requests = server.received_requests().await.unwrap();
    let form = String::from_utf8(requests[0].body.clone()).unwrap();
    for name in ["greeting/SKILL.md", "greeting/.env.example"] {
        let part = format!("name=\"files[]\"; filename=\"{name}\"");
        assert!(form.contains(&part), "no {part:?} in {form}");
    }
}

/// The filter goes on every page, not only the first.
#[tokio::test]
async fn skills_from_walks_every_page_of_a_source() {
    let (server, client) = setup().await;
    let page = |next: Option<&str>| {
        json!({
            "data": [serde_json::from_str::<Value>(SKILL).unwrap()],
            "next_page": next,
        })
    };
    Mock::given(method("GET"))
        .and(path("/v1/skills"))
        .and(query_param("page", "page_2"))
        .and(query_param("limit", "100"))
        .and(query_param("source", "custom"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(None)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/skills"))
        .and(query_param_is_missing("page"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(page(Some("page_2"))),
        )
        .mount(&server)
        .await;

    let custom = client.skills_from(SkillSource::Custom);
    assert_eq!(custom.try_collect::<Vec<_>>().await.unwrap().len(), 2);

    // By hand too, limit included.
    let query = skills::Query::default()
        .source(SkillSource::Custom)
        .limit(5);
    let first = client.skills_page(query.clone()).await.unwrap();
    let next = query.next(&first).unwrap();
    assert_eq!(next, query.clone().page("page_2"));
    let last = skills::Page::default();
    assert_eq!(query.next(&last), None);

    client.skills_page(skills::Query::default()).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.last().unwrap().url.query(), None);
}

#[tokio::test]
async fn skill_versions_are_listed_found_downloaded_and_deleted() {
    let (server, client) = setup().await;
    let versions = format!("/v1/skills/{SKILL_ID}/versions");
    let version = format!("{versions}/{SKILL_VERSION_ID}");
    let get = |url: String, body: &'static str| {
        Mock::given(method("GET"))
            .and(path(url))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
    };
    get(format!("/v1/skills/{SKILL_ID}"), SKILL).await;
    get(
        versions.clone(),
        include_str!("../test/data/skills/versions.json"),
    )
    .await;
    get(format!("{versions}/latest"), SKILL_VERSION).await;
    get(format!("{version}/content"), "PK").await;
    let delete = |url: String, body: ResponseTemplate| {
        Mock::given(method("DELETE"))
            .and(path(url))
            .respond_with(body)
            .up_to_n_times(1)
            .mount(&server)
    };
    delete(
        version.clone(),
        ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/skills/version_deleted.json"
        )),
    )
    .await;
    delete(
        version,
        ResponseTemplate::new(400).set_body_string(include_str!(
            "../test/data/skills/only_version.error.json"
        )),
    )
    .await;
    delete(
        format!("/v1/skills/{SKILL_ID}"),
        ResponseTemplate::new(200)
            .set_body_string(include_str!("../test/data/skills/deleted.json")),
    )
    .await;

    let skill = client.skill(SKILL_ID).await.unwrap();
    let query = TokenQuery::default().limit(1);
    let page = client.skill_versions_page(&skill, query).await.unwrap();
    assert_eq!(page.next().unwrap().page, page.next_page);

    let latest = client.skill_version(&skill, "latest").await.unwrap();
    let zip = client
        .download_skill_version(&skill, &latest)
        .await
        .unwrap();
    assert_eq!(zip, b"PK");
    let gone = client.delete_skill_version(&skill, &latest).await.unwrap();
    assert_eq!(gone.id, latest.id);
    let Error::Anthropic(AnthropicError::InvalidRequest { message, .. }) =
        client
            .delete_skill_version(&skill, &latest)
            .await
            .unwrap_err()
    else {
        panic!("expected the API's refusal");
    };
    assert!(message.contains("only version"), "{message}");
    assert_eq!(client.delete_skill(&skill).await.unwrap().id, skill.id);

    // An id that is sent is one path segment, slashes and all.
    client.skill("../models").await.unwrap_err();
    let requests = server.received_requests().await.unwrap();
    let last = requests.last().unwrap().url.path();
    assert_eq!(last, "/v1/skills/..%2Fmodels");
}

/// A list whose next page is the one just asked for ends its stream with an
/// error, after its items, instead of fetching that page forever.
#[tokio::test]
async fn a_stuck_list_ends_its_stream_with_an_error() {
    let page = |item: &str| {
        let item: Value = serde_json::from_str(item).unwrap();
        json!({
            "data": [item], "next_page": "same",
            "has_more": true, "first_id": "same", "last_id": "same",
        })
    };
    let batch = batch_meta("in_progress", None).to_string();
    for (url, item) in [
        ("/v1/files", FILE),
        ("/v1/skills", SKILL),
        ("/v1/skills/skill_1/versions", SKILL_VERSION),
        ("/v1/messages/batches", batch.as_str()),
    ] {
        let (server, client) = setup().await;
        Mock::given(method("GET"))
            .and(path(url))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(item)))
            // The first page, and the one it names, once.
            .expect(2)
            .mount(&server)
            .await;
        // Bounded, or a stream that never ends would hang the test.
        macro_rules! outcomes {
            ($stream:expr) => {
                $stream.map(|item| item.map(drop)).take(5).collect().await
            };
        }
        let outcomes: Vec<Result<(), Error>> = match url {
            "/v1/files" => outcomes!(client.files()),
            "/v1/skills" => outcomes!(client.skills()),
            "/v1/messages/batches" => outcomes!(client.batches()),
            _ => outcomes!(client.skill_versions("skill_1")),
        };
        assert!(
            matches!(
                &outcomes[..],
                [Ok(()), Ok(()), Err(Error::UnexpectedResponse { .. })]
            ),
            "{url}: {outcomes:?}"
        );
    }
}

/// A custom endpoint's own `limit` (the old `MODELS_URL` had one) is replaced,
/// not repeated; what is not ours is kept.
#[tokio::test]
async fn a_query_replaces_the_endpoints_own() {
    use misanthropic::model::{self, Lifecycle};

    let (server, mut client) = setup().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [], "has_more": false,
        })))
        .mount(&server)
        .await;
    let sent = async |client: &Client, query: model::Query| {
        client.models_page(query).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        requests.last().unwrap().url.query().unwrap().to_owned()
    };
    let url = |query| {
        let mut url = url::Url::clone(&client.models_url);
        url.set_query(Some(query));
        std::sync::Arc::new(url)
    };
    let own = url("team=a%26b&limit=1000&before_id=m&lifecycle[]=active");
    client.models_url = own;

    let query = model::Query::default();
    // Nothing asked for: the endpoint's stand.
    let untouched = "team=a%26b&limit=1000&before_id=m&lifecycle[]=active";
    assert_eq!(sent(&client, query.clone()).await, untouched);
    let query = query.limit(5).after("n").lifecycle(Lifecycle::Retired);
    assert_eq!(
        sent(&client, query).await,
        "team=a%26b&limit=5&after_id=n&lifecycle%5B%5D=retired"
    );
}

/// An empty id would name no one, and the request would go on as if none had
/// been asked for.
#[tokio::test]
async fn an_empty_workspace_or_profile_is_refused() {
    let (server, client) = setup().await;
    for client in [
        client.clone().workspace_id(""),
        client.clone().user_profile_id(""),
        client.clone().workspace_id("a\nb"),
    ] {
        let error = client.message(prompt()).await.unwrap_err();
        assert!(error.to_string().contains("header value"), "{error}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// The MCP and advisor blocks can be made for a mock, outside the crate where
/// their variants are `#[non_exhaustive]`.
#[test]
fn mcp_and_advisor_blocks_have_constructors() {
    use misanthropic::{
        prompt::message::{AdvisorToolResultContent, Block, Content},
        response::IncompleteBlock,
        stream::Event,
        tool::{McpTool, McpToolListing, Use},
    };

    let call = || Use::new("search", json!({ "q": "x" })).with_id("mcptoolu_1");
    let tools = [McpTool::new("search", json!({ "type": "object" }))];
    let content = Content(vec![
        McpToolListing::new("wiki", tools).into(),
        Block::mcp_tool_use(call(), "wiki"),
        Block::mcp_tool_result("mcptoolu_1", "Found.", false),
        Block::advisor_tool_result(
            "srvtoolu_1",
            AdvisorToolResultContent::result("Close it first.", None),
        ),
    ]);
    let wire = serde_json::to_value(&content).unwrap();
    let kinds: Vec<_> = wire
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "mcp_tool_listing",
            "mcp_tool_use",
            "mcp_tool_result",
            "advisor_tool_result"
        ]
    );
    assert!(Event::mcp_tool_use(call(), "wiki").is_mcp_tool_use());
    let part = IncompleteBlock::mcp_tool_use("mcptoolu_1", "a", "wiki", "{");
    let part = serde_json::to_value(part).unwrap();
    assert_eq!(part["type"], "incomplete_mcp_tool_use");
}

/// With nobody to read the log, a body is serialized once, to be sent.
#[tokio::test]
async fn a_body_is_not_copied_for_a_log_no_one_reads() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Counted(AtomicUsize);

    impl serde::Serialize for Counted {
        fn serialize<S: serde::Serializer>(
            &self,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            serializer.serialize_unit()
        }
    }

    let (server, client) = setup().await;
    let body = Counted::default();
    client.post_raw(server.uri(), &body).await.unwrap();
    assert_eq!(body.0.load(Ordering::Relaxed), 1);
}

/// `reqwest` 0.13 names the URL a body came from when reading it fails, and
/// that of a redirect within the host is the server's to choose.
#[tokio::test]
async fn a_body_cut_short_never_names_a_url_that_quotes_the_key() {
    use std::io::{BufRead, BufReader, Read, Write};

    /// Redirect one request to a URL that quotes the key, or answer the next,
    /// which is for that URL, with less of a body than it said.
    fn answer(stream: std::net::TcpStream, status: &str) {
        let mut stream = BufReader::new(stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut head).unwrap(), 0);
        }
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .map_or(0, |length| length.parse().unwrap());
        stream.read_exact(&mut vec![0; length]).unwrap();
        let answer = if head.lines().next().unwrap().contains(&key()) {
            format!("{status}\r\ncontent-length: 9\r\n\r\n{{")
        } else {
            format!(
                "307 Moved\r\nlocation: /{}\r\ncontent-length: 0\r\n\
                 connection: close\r\n\r\n",
                key()
            )
        };
        write!(stream.get_mut(), "HTTP/1.1 {answer}").unwrap();
    }

    for status in ["200 OK", "500 Oops"] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                answer(stream.unwrap(), status);
            }
        });
        let client = Client::new(key()).unwrap().base_url(base).unwrap();
        for error in [
            client.message(prompt()).await.map(drop),
            client.count_tokens(prompt()).await.map(drop),
            client.models().await.map(drop),
            client.download_file("file_1").await.map(drop),
            client.download_skill_version("s", "1").await.map(drop),
        ] {
            let error = error.unwrap_err();
            match &error {
                Error::HTTP(e) if status.starts_with("200") => {
                    assert!(e.is_decode(), "{error:?}");
                }
                Error::NonJsonResponse { status: 500, .. } => {
                    assert!(status.starts_with("500"));
                }
                error => panic!("{status}: {error:?}"),
            }
            let shown = format!("{error} {error:?}");
            assert!(!shown.contains(&key()), "{shown}");
        }
    }
}

/// `reqwest` would send `x-api-key` on to wherever a redirect points. Within
/// one host it is followed, as for the slash the API's own 307 drops.
#[tokio::test]
async fn a_redirect_never_takes_the_key_to_another_host() {
    let (server, client) = setup().await;
    let client = client.workspace_id("wrkspc_1").user_profile_id("uprof_1");
    let (elsewhere, _) = setup().await;
    let redirect = |to: String| {
        ResponseTemplate::new(307).insert_header("location", to.as_str())
    };
    Mock::given(path("/v1/messages/count_tokens"))
        .respond_with(redirect(format!("{}/v1/messages", elsewhere.uri())))
        .mount(&server)
        .await;
    Mock::given(path("/v1/models"))
        .respond_with(redirect(elsewhere.uri()))
        .mount(&server)
        .await;
    Mock::given(path("/v1/messages"))
        .respond_with(redirect("/v1/messages/".into()))
        .mount(&server)
        .await;
    Mock::given(path("/v1/messages/"))
        .and(header("x-api-key", key().as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/system_after_server_tool.response.json"
        )))
        .mount(&server)
        .await;

    let mut bearer = client.clone();
    bearer.credential = Key::bearer("not-a-token".into()).unwrap().into();
    for client in [client.clone(), bearer] {
        for error in [
            client.count_tokens(prompt()).await.unwrap_err(),
            client.models().await.unwrap_err(),
        ] {
            assert!(matches!(error, Error::HTTP(_)), "{error:?}");
            let message = error.to_string();
            assert!(message.contains("which is not followed"), "{message}");
            assert!(!error.is_retryable());
            assert!(message.contains(&elsewhere.uri()), "{message}");
        }
    }
    assert!(elsewhere.received_requests().await.unwrap().is_empty());

    client.message(prompt()).await.unwrap();
}

/// The endpoints are public fields, so any URL can be in one.
#[tokio::test]
async fn an_endpoint_that_can_have_no_path_is_an_error() {
    let mut client = Client::new(key()).unwrap();
    client.models_url =
        std::sync::Arc::new(reqwest::Url::parse("data:x").unwrap());
    let error = client.model("claude-opus-5-6").await.unwrap_err();
    assert!(matches!(error, Error::InvalidInput { .. }), "{error:?}");
}

/// Nor does a caller's own HTTP client, made with the crate's builder, which
/// has the crate's headers too.
#[tokio::test]
async fn http_builder_keeps_the_settings_of_the_client() {
    let (server, _) = setup().await;
    let (elsewhere, _) = setup().await;
    let away = elsewhere.uri();
    Mock::given(header("user-agent", Client::USER_AGENT))
        .and(header("content-type", "application/json"))
        .respond_with(
            ResponseTemplate::new(307).insert_header("location", away.as_str()),
        )
        .expect(1)
        .mount(&server)
        .await;

    let http = Client::http_builder().no_proxy().build().unwrap();
    let error = http.get(server.uri()).send().await.unwrap_err();
    assert!(error.is_redirect(), "{error:?}");
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

/// Nor does the URL that an ended batch gives for its results, whatever kind
/// of credential it is: they come from where the batch is, as they do through
/// a gateway that leaves that URL as the API wrote it.
#[tokio::test]
async fn results_are_never_fetched_from_another_host() {
    let (server, client) = setup().await;
    let (elsewhere, _) = setup().await;
    let url = format!("{}/v1/messages/batches/x/results", elsewhere.uri());
    let mut ended = batch_meta("ended", Some(url));
    // Nor by the id in the answer.
    ended["id"] = "msgbatch_another".into();
    let polled = format!("/gw/v1/messages/batches/{BATCH_ID}");
    Mock::given(path(&polled))
        .respond_with(ResponseTemplate::new(200).set_body_json(&ended))
        .mount(&server)
        .await;
    Mock::given(path(format!("{polled}/results")))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/batches/results.jsonl"
        )))
        .expect(2)
        .mount(&server)
        .await;
    let gateway = format!("{}/gw", server.uri());
    let client = Client::from_credential(client.credential.clone());
    let client = client.base_url(gateway).unwrap();
    let mut bearer = client.clone();
    bearer.credential = Key::bearer("not-a-token".into()).unwrap().into();
    for client in [client, bearer] {
        let meta: Meta =
            serde_json::from_value(batch_meta("in_progress", None)).unwrap();
        let pending = Pending::new(Vec::<(Id, Prompt)>::new(), meta);
        let polled = client.batch_poll(pending).await;
        assert!(matches!(polled, Ok(Batch::Ready(_))));
    }
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

/// Nor does `models`, which collects its list, go on forever, nor stop short
/// in silence at a page that says there are more and not where.
#[tokio::test]
async fn a_list_that_cannot_go_on_is_an_error() {
    let first: Value = serde_json::from_str(include_str!(
        "../test/data/models/list_beta.response.json"
    ))
    .unwrap();
    let page = |last_id: Option<&str>| {
        let mut page = first.clone();
        page["has_more"] = true.into();
        page["last_id"] = last_id.into();
        page
    };
    let empty = json!({ "data": [], "has_more": true });
    for (pages, requests) in [
        (vec![page(Some("m")), page(Some("m"))], 2),
        (vec![page(Some("m")), empty.clone()], 2),
        (vec![page(None)], 1),
        (vec![empty], 1),
    ] {
        let (server, client) = setup().await;
        for (n, page) in pages.iter().enumerate() {
            let mock = Mock::given(method("GET")).and(path("/v1/models"));
            let mock = match n {
                0 => mock.and(query_param_is_missing("after_id")),
                _ => mock.and(query_param("after_id", "m")),
            };
            mock.respond_with(ResponseTemplate::new(200).set_body_json(page))
                .mount(&server)
                .await;
        }
        let error = client.models().await.unwrap_err();
        assert!(matches!(error, Error::UnexpectedResponse { .. }), "{error}");
        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent.len(), requests, "{pages:?}");
    }
}

/// An id that `url` would drop or resolve, and so name another endpoint, is an
/// error, and so is a file name that would break its header. Nothing is sent.
#[tokio::test]
async fn an_id_that_is_no_path_segment_is_refused_unsent() {
    let (server, client) = setup().await;
    let refused = |error: Error| {
        assert!(matches!(error, Error::InvalidInput { .. }), "{error:?}");
    };
    for id in ["", ".", "..", ".\t.", "a\nb"] {
        refused(client.skill(id).await.unwrap_err());
        refused(client.delete_skill(id).await.unwrap_err());
        let version = client.delete_skill_version(SKILL_ID, id).await;
        refused(version.unwrap_err());
        let version = client.skill_version(id, "latest").await;
        refused(version.unwrap_err());
        let content = client.download_skill_version(id, "latest").await;
        refused(content.unwrap_err());
        let version = client
            .create_skill_version(id, ("SKILL.md", "Florp."))
            .await;
        refused(version.unwrap_err());
        let versions = client.skill_versions(id).try_next().await;
        refused(versions.unwrap_err());

        refused(client.file(id).await.unwrap_err());
        refused(client.download_file(id).await.unwrap_err());
        refused(client.delete_file(id).await.unwrap_err());
        refused(client.batch_meta(id).await.unwrap_err());
        refused(client.batch_results(id).await.unwrap_err());
        refused(client.batch_cancel(id).await.unwrap_err());
        refused(client.batch_delete(id).await.unwrap_err());
    }
    for id in ["", ".", ".."] {
        refused(client.model(id).await.unwrap_err());
    }
    for name in ["a\r\nb.md", "a\nb.md"] {
        refused(client.create_skill((name, "x")).await.unwrap_err());
        refused(client.upload_file((name, "x")).await.unwrap_err());
    }
    assert!(server.received_requests().await.unwrap().is_empty());

    let error = client.skill("..").await.unwrap_err();
    assert_eq!(error.to_string(), r#"".." is not a valid id"#);
    assert_eq!(serde_json::to_value(&error).unwrap()["value"], "..");

    // Already escaped, it is escaped again, not resolved.
    client.skill("%2e%2e").await.unwrap_err();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].url.path(), "/v1/skills/%252e%252e");
}

/// The base URL of a server that gives every request this answer, byte for
/// byte, and hangs up.
fn raw(answer: impl Into<Vec<u8>>) -> String {
    use std::io::{BufRead, BufReader, Read, Write};

    let answer = answer.into();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        'connections: for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                // A client can connect, and then not need to.
                if !stream.read_line(&mut line).is_ok_and(|n| n > 0) {
                    continue 'connections;
                }
                if let Some(n) = line.strip_prefix("content-length: ") {
                    length = n.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            stream.read_exact(&mut vec![0; length]).unwrap();
            stream.get_mut().write_all(&answer).unwrap();
        }
    });
    base
}

/// The status is known before the body is, and says whether to try again.
#[tokio::test]
async fn a_failure_whose_body_is_cut_off_keeps_its_status() {
    for (status, retryable) in [(503, true), (429, true), (400, false)] {
        let base = raw(format!(
            "HTTP/1.1 {status} No\r\ncontent-length: 500\r\n\r\nno room"
        ));
        let client = Client::new(key()).unwrap().base_url(base).unwrap();
        for error in [
            client.message(prompt()).await.map(drop).unwrap_err(),
            client.models().await.map(drop).unwrap_err(),
        ] {
            assert_eq!(error.is_retryable(), retryable, "{error}");
            // What came is shown, and that there was to be more.
            let shown = error.to_string();
            assert!(shown.contains(&status.to_string()), "{shown}");
            assert!(shown.contains("no room"), "{shown}");
            assert!(shown.contains("cut off"), "{shown}");
        }
    }

    // One that can be read all the same is itself.
    let body = error_body("overloaded_error", "busy");
    let base = raw(format!(
        "HTTP/1.1 529 No\r\ncontent-length: 500\r\n\r\n{body}"
    ));
    let client = Client::new(key()).unwrap().base_url(base).unwrap();
    let error = client.message(prompt()).await.unwrap_err();
    assert!(matches!(
        error,
        Error::Anthropic(AnthropicError::Overloaded { .. })
    ));
}

/// The bug: it was not, so the loop in `batch::Error`'s docs gave up on a batch
/// whose download was cut off.
#[tokio::test]
async fn an_answer_that_breaks_off_is_retryable() {
    let base = raw("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
         content-length: 500\r\n\r\n{\"id\":");
    let client = Client::new(key()).unwrap().base_url(base).unwrap();
    for error in [
        client.message(prompt()).await.map(drop).unwrap_err(),
        client.batch_results(BATCH_ID).await.map(drop).unwrap_err(),
    ] {
        assert!(matches!(error, Error::HTTP(_)), "{error:?}");
        assert!(error.is_retryable(), "{error:?}");
    }
}

/// Whatever the status, the kind and the body: the API's docs have
/// `retry-after` heeded wherever it is.
#[tokio::test]
async fn every_failure_says_how_long_to_wait() {
    let odd = json!({
        "type": "error",
        "error": {
            "type": "api_error",
            "message": "try later",
            "details": { "error_code": "authorization_check_unavailable" },
        },
    });
    for (status, body) in [
        (503, odd.to_string()),
        (504, error_body("timeout_error", "slow").to_string()),
        (429, error_body("invalid_request_error", "no").to_string()),
        (429, error_body("rate_limit_error", "no").to_string()),
        (418, error_body("teapot_error", "no").to_string()),
        (429, "Too many requests".into()),
    ] {
        let (server, client) = setup().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(status)
                    .insert_header("retry-after", "30")
                    .set_body_string(&body),
            )
            .mount(&server)
            .await;
        let error = client.message(prompt()).await.unwrap_err();
        let wait = Some(std::time::Duration::from_secs(30));
        assert_eq!(error.retry_after(), wait, "{body}");
        if let Error::Anthropic(error) = &error {
            assert_eq!(error.retry_after(), wait, "{body}");
            // It is written with the error, and read back.
            let json = serde_json::to_value(error).unwrap();
            assert_eq!(json["retry_after"], 30, "{body}");
            let read: AnthropicError = serde_json::from_value(json).unwrap();
            assert_eq!(&read, error);
        }
        let json = serde_json::to_string(&error).unwrap();
        assert!(json.contains(r#""retry_after":30"#), "{json}");
    }
}

/// A 200 to a request for a stream that says it is something else is not
/// parsed as one, which would find no events in it and no error either.
#[tokio::test]
async fn an_answer_that_is_no_stream_is_an_error() {
    let overloaded = error_body("overloaded_error", "busy").to_string();
    for (kind, body) in [
        ("application/json", MESSAGE),
        ("application/json; charset=utf-8", overloaded.as_str()),
        ("text/html", "<html>Log in to the Wi-Fi</html>"),
    ] {
        let (server, client) = setup().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, kind))
            .mount(&server)
            .await;
        let error = client.stream(prompt()).await.map(drop).unwrap_err();
        match &error {
            Error::UnexpectedResponse { message } => {
                assert_eq!(*message, "Expected a stream, got a message.");
                assert_eq!(body, MESSAGE);
                // It is not lost to one who takes either.
                let either = client.request(prompt().stream()).await.unwrap();
                let misanthropic::Response::Message { message } = either else {
                    panic!("not a stream");
                };
                assert_eq!(message.id, "msg_01MrmMsHowupXYxTKoBoqs9e");
            }
            Error::Anthropic(AnthropicError::Overloaded { .. }) => {
                assert_eq!(body, overloaded);
                assert!(error.is_retryable());
            }
            Error::Parse(_) => assert!(body.starts_with("<html>")),
            error => panic!("{error:?}"),
        }
    }
}

/// `P` is anything that serializes, so a text compiles where a prompt goes.
#[tokio::test]
async fn a_prompt_that_is_no_object_is_an_error() {
    let (server, client) = setup().await;
    for error in [
        client.message("Hello").await.map(drop),
        client.stream("Hello").await.map(drop),
        client.message(["Hello"]).await.map(drop),
        client.stream(None::<Prompt>).await.map(drop),
        client.message(7).await.map(drop),
    ] {
        let error = error.unwrap_err();
        assert!(matches!(error, Error::InvalidInput { .. }), "{error:?}");
        assert!(!error.to_string().contains("Hello"), "{error}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// The API refuses `stream` in a batch, and only once the batch has ended.
#[tokio::test]
async fn a_batch_does_not_stream() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(batch_meta("in_progress", None)),
        )
        .mount(&server)
        .await;
    client.batch([prompt().stream()]).await.unwrap();
    client
        .tagged_batch([("one", prompt().stream())])
        .await
        .unwrap();
    for n in [0, 1] {
        let sent = sent(&server, n).await;
        let params = &sent["requests"][0]["params"];
        assert!(params["messages"].is_array(), "{sent}");
        assert!(params.get("stream").is_none(), "{sent}");
    }
}

#[tokio::test]
async fn every_request_names_this_crate() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .mount(&server)
        .await;
    client.message(prompt()).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].headers["user-agent"], Client::USER_AGENT);
}

/// `reqwest` leaves out why it could not send a request.
#[tokio::test]
async fn a_serialized_http_error_says_why() {
    let (_server, client) = setup().await;
    let client = client.workspace_id("a\nb");
    let error = client.message(prompt()).await.unwrap_err();
    let json = serde_json::to_value(&error).unwrap();
    let message = json["message"].as_str().unwrap();
    assert!(message.contains("header value"), "{message}");
    assert_eq!(error.to_string(), format!("HTTP error: {message}"));
}

/// The number in an error's message is the response's, not the one its kind
/// usually has.
#[tokio::test]
async fn an_error_names_the_status_it_came_with() {
    for (status, kind, shown) in [
        (503, "api_error", "api error (503): m"),
        (500, "api_error", "api error (500): m"),
        (422, "invalid_request_error", "invalid request (422): m"),
        (402, "billing_error", "billing (402): m"),
        (504, "timeout_error", "timeout (504): m"),
    ] {
        let (server, client) = setup().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(status)
                    .set_body_json(error_body(kind, "m")),
            )
            .mount(&server)
            .await;
        let error = client.message(prompt()).await.unwrap_err();
        assert_eq!(error.to_string(), format!("Anthropic error: {shown}"));
    }
    // With no response there is only the usual one, if there is one.
    let error = AnthropicError::new("api_error", "m");
    assert_eq!(error.to_string(), "api error (500): m");
    let error = AnthropicError::new("timeout_error", "m");
    assert_eq!(error.to_string(), "timeout: m");
}

/// A proxy that quotes the request shows an MCP server's token, which is no
/// more for the caller's log than for ours.
#[tokio::test]
async fn an_error_does_not_show_a_named_secret() {
    let (server, client) = setup().await;
    let body = json!({
        "upstream": "rejected",
        "request": { "authorization_token": "MCPSECRET" },
    });
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(body))
        .mount(&server)
        .await;
    let error = client.message(prompt()).await.unwrap_err();
    let shown = format!(
        "{error} {error:?} {}",
        serde_json::to_string(&error).unwrap()
    );
    assert!(!shown.contains("MCPSECRET"), "{shown}");
    assert!(shown.contains("[REDACTED]"), "{shown}");
    assert!(shown.contains("rejected"), "{shown}");
}

/// The bug: only the client's own credential was left out of what a server
/// quotes, and other secrets only by their name in JSON.
#[tokio::test]
async fn an_error_does_not_quote_a_secret_of_the_request() {
    const SECRETS: [&str; 4] = [
        "mcp/S3cret+9f8e7d6c==",
        "path-0123456789abcdef",
        "credit_ABCDEFGH/ijkl==",
        "resume_ZYXWVUTS/rqpo==",
    ];
    let [token, path, credit, resumption] = SECRETS;
    let prompt = prompt()
        .add_mcp_server(
            McpServer::new("a", format!("https://mcp.example.com/{path}/mcp"))
                .authorization_token(token.to_string()),
        )
        .fallback_credit_token(credit)
        .resumption(misanthropic::prompt::ResumptionToken::from(resumption));

    // As the server gets it.
    let (server, client) = setup().await;
    client.message(&prompt).await.unwrap_err();
    let request = sent(&server, 0).await;
    let text = request.to_string();
    for secret in SECRETS {
        assert!(text.contains(secret), "{secret} in {text}");
    }
    let html = text.replace('&', "&amp;").replace('"', "&quot;");
    let quotes = [
        text.clone(),
        text.replace('/', r"\/"),
        text.replace('"', "'"),
        html.replace('/', "&#x2F;").replace('=', "&#61;"),
        html,
        serde_json::to_string(&text).unwrap(),
    ];

    for quote in quotes {
        let error = error_body("api_error", &format!("upstream: {quote}"));
        let mut detailed = error_body("api_error", "upstream");
        detailed["error"]["details"] = json!({
            "error_code": "x", "said": quote, "request": request,
        });
        let odd = json!({"type": "message_start", "message": quote, "é": 1});
        for (body, stays) in [
            (error.to_string(), "upstream"),
            (detailed.to_string(), "error_code"),
            (odd.to_string(), "e"),
            (format!("<pre>upstream: {quote}</pre>"), "upstream"),
            (json!(quote).to_string(), "model"),
        ] {
            let mut errors = vec![];
            for status in [200, 400] {
                let (server, client) = setup().await;
                Mock::given(method("POST"))
                    .respond_with(
                        ResponseTemplate::new(status)
                            .set_body_string(body.as_str()),
                    )
                    .mount(&server)
                    .await;
                let error = client.message(&prompt).await.unwrap_err();
                errors.push((
                    format!("{error}\n{error:?}"),
                    serde_json::to_string(&error).unwrap(),
                ));
                if status == 200 {
                    continue;
                }
                // The same in a batch.
                let error = client.batch([&prompt]).await.unwrap_err();
                errors.push((
                    format!("{error}\n{error:?}"),
                    serde_json::to_string(&error).unwrap(),
                ));
            }
            let (server, client) = setup().await;
            let event = format!("event: error\ndata: {body}\n\n");
            Mock::given(method("POST"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_raw(event, "text/event-stream"),
                )
                .mount(&server)
                .await;
            let mut stream = client.stream(&prompt).await.unwrap();
            let error = stream.next().await.unwrap().unwrap_err();
            errors.push((
                format!("{error}\n{error:?}"),
                serde_json::to_string(&error).unwrap(),
            ));

            for (shown, json) in errors {
                let shown = format!("{shown}\n{json}");
                // Escaped or not, some of these is in each.
                for part in
                    ["S3cret", "9f8e7d", "0123456789", "ABCDEFGH", "ZYXWVUTS"]
                {
                    assert!(!shown.contains(part), "{part} in {shown}");
                }
                // This one says only what it expected.
                let says = shown.contains(stays)
                    || shown.starts_with("Parse error: expected value");
                assert!(says, "{stays} not in {shown}");
            }
        }
    }
}

/// The bug: 8 letters of a path were enough to take a word out of an error.
#[tokio::test]
async fn an_error_keeps_the_words_an_mcp_url_has_too() {
    for (url, message) in [
        (
            "https://mcp.example.com/messages-endpoint-v1",
            "messages.3.content.0: tool_use ids must be unique",
        ),
        (
            "https://gitmcp.io/modelcontextprotocol/x",
            "unsupported modelcontextprotocol version",
        ),
        (
            "https://MCP.Example-Requests.com/mcp",
            "mcp.example-requests.com failed: too many requests",
        ),
    ] {
        let (server, client) = setup().await;
        let body = error_body("invalid_request_error", message);
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_json(body))
            .mount(&server)
            .await;
        let prompt = prompt().add_mcp_server(McpServer::new("a", url));
        let Error::Anthropic(error) = client.message(prompt).await.unwrap_err()
        else {
            panic!("not an API error");
        };
        assert_eq!(error.message(), message);
    }
}

/// A gateway can take its key in the query, which a page that echoes the
/// request shows, and so did the error of a connection that failed.
#[tokio::test]
async fn an_error_does_not_quote_the_query_of_the_base_url() {
    const SECRET: &str = "SUPERSECRETVALUE123";
    let (server, _) = setup().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(|request: &Request| {
            let url = &request.url;
            let query = url.query().unwrap_or_default();
            ResponseTemplate::new(404).set_body_string(format!(
                "<pre>Cannot serve {}?{query}</pre>",
                url.path()
            ))
        })
        .mount(&server)
        .await;
    // Nothing listens on the first port.
    for (base, says) in [
        (server.uri(), "Cannot serve"),
        ("http://127.0.0.1:1".into(), "http://127.0.0.1:1/gw/v1/"),
    ] {
        let base = format!("{base}/gw?code={SECRET}");
        let client = Client::new(key()).unwrap().base_url(&base).unwrap();
        for error in [
            client.message(prompt()).await.unwrap_err(),
            client.models().await.unwrap_err(),
            client.file("file_1").await.unwrap_err(),
            client.batch_cancel("b").await.unwrap_err(),
            client.upload_file(("a", "b")).await.unwrap_err(),
            // The caller's own URL.
            Client::new(key())
                .unwrap()
                .request_custom(prompt(), base.replace('?', "/v1/x?"))
                .await
                .err()
                .unwrap(),
        ] {
            let json = serde_json::to_string(&error).unwrap();
            let shown = format!("{error} {error:?} {json}");
            assert!(!shown.contains(SECRET), "{shown}");
            assert!(shown.contains(says), "{shown}");
        }
    }
    // What we ask with is no secret.
    let client = Client::new(key()).unwrap().base_url(server.uri()).unwrap();
    let query = Query::default().after("msgbatch_0123456789");
    let error = client.batches_page(query).await.unwrap_err();
    assert!(error.to_string().contains("msgbatch_0123456789"), "{error}");
}

/// The bug: an empty page ended a list in an error, though it named the next.
#[tokio::test]
async fn an_empty_page_is_not_the_end() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn walk(
        empty: usize,
    ) -> [(Result<usize, Error>, Result<usize, Error>); 3] {
        let (server, client) = setup().await;
        let n = AtomicUsize::new(0);
        Mock::given(method("GET"))
            .respond_with(move |request: &Request| {
                let item = match request.url.path() {
                    "/v1/files" => FILE,
                    "/v1/skills" => SKILL,
                    _ => SKILL_VERSION,
                };
                let item: Value = serde_json::from_str(item).unwrap();
                // An item, the empty pages, and the same number again before
                // the last item, which is another.
                let first = !request.url.as_str().contains("page=");
                if first {
                    n.store(0, Ordering::SeqCst);
                }
                let at = n.fetch_add(1, Ordering::SeqCst);
                let page = match at {
                    _ if at == empty => {
                        json!({ "data": [item], "next_page": "item" })
                    }
                    _ if at <= 2 * empty => {
                        json!({ "data": [], "next_page": format!("p{at}") })
                    }
                    _ => json!({ "data": [], "next_page": null }),
                };
                ResponseTemplate::new(200).set_body_json(page)
            })
            .mount(&server)
            .await;
        macro_rules! ends {
            ($stream:expr) => {{
                let count =
                    $stream.try_fold(0, |n, _| async move { Ok(n + 1) });
                let all = count.await;
                let first = $stream.next().await.unwrap().map(|_| 1);
                (all, first)
            }};
        }
        [
            ends!(client.files()),
            ends!(client.skills()),
            ends!(client.skill_versions("skill_1")),
        ]
    }

    for empty in [1, 99] {
        for (all, first) in walk(empty).await {
            assert_eq!((all.unwrap(), first.unwrap()), (1, 1), "{empty}");
        }
    }
    for (all, first) in walk(100).await {
        for error in [all.unwrap_err(), first.unwrap_err()] {
            let says = "its last 100 pages were empty";
            assert!(error.to_string().contains(says), "{error}");
        }
    }
}

/// A token too short to look for goes by its name, in an error of the API's as
/// in any other.
#[tokio::test]
async fn an_error_does_not_quote_a_short_secret_by_name() {
    let (server, client) = setup().await;
    let prompt = prompt().add_mcp_server(
        McpServer::new("a", "https://mcp.example.com/mcp")
            .authorization_token("ab".to_string()),
    );
    let quoted = json!({"authorization_token": "ab", "name": "about"});
    let mut body = error_body("api_error", &format!("about: {quoted}"));
    body["error"]["details"] = json!({"error_code": "x", "input": quoted});
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(body))
        .mount(&server)
        .await;
    let error = client.message(prompt).await.unwrap_err();
    let Error::Anthropic(error) = error else {
        panic!("{error:?}");
    };
    let shown = r#"{"authorization_token":"[REDACTED]","name":"about"}"#;
    assert_eq!(error.message(), format!("about: {shown}"));
    let details = error.info().details.as_ref().unwrap();
    assert_eq!(details.other["input"].to_string(), shown);
    assert_eq!(error.error_code(), Some(&"x".into()));
}

/// The bug: only an event of a stream had a limit, and any other answer was
/// read for as long as it came.
#[tokio::test]
async fn an_answer_over_the_limit_is_an_error() {
    let limit = MESSAGE.len();
    let answer = |body: String| async {
        let (server, client) = setup().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        (server, client.buffer_limit(limit))
    };
    // As long as the limit is not longer.
    let (_server, client) = answer(MESSAGE.into()).await;
    client.message(prompt()).await.unwrap();
    assert_eq!(client.download_file("f").await.unwrap().len(), limit);

    let (_server, client) = answer(format!("{MESSAGE} ")).await;
    for error in [
        client.message(prompt()).await.unwrap_err(),
        client.count_tokens(prompt()).await.unwrap_err(),
        client.models().await.unwrap_err(),
        client.batch([prompt()]).await.unwrap_err(),
        client.batch_cancel("b").await.unwrap_err(),
        client.delete_file("f").await.unwrap_err(),
        client.upload_file(("a", "b")).await.unwrap_err(),
        client.download_file("f").await.unwrap_err(),
        client.download_skill_version("s", "v").await.unwrap_err(),
    ] {
        assert!(
            matches!(error, Error::TooLong { limit: l, .. } if l == limit),
            "{error:?}"
        );
        assert!(!error.is_retryable());
        let text = error.to_string();
        assert!(text.contains(&format!("limit of {limit} bytes")), "{text}");
        assert!(text.contains("`Client::buffer_limit` sets"), "{text}");
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["type"], "too_long");
        assert_eq!(json["limit"], limit);
    }
}

/// The limit is for each result of a batch: all of them can be far longer, and
/// one that is too long is named, without the others being lost.
#[tokio::test]
async fn a_batch_result_over_the_limit_is_named() {
    let line = |id: &str, text: &str| {
        let mut message: Value = serde_json::from_str(MESSAGE).unwrap();
        message["content"] = json!([{ "type": "text", "text": text }]);
        // The id first, as the API has it; `json!` would sort them.
        format!(
            r#"{{"custom_id":"{id}","result":{{"type":"succeeded","message":{message}}}}}"#
        )
    };
    let id = |n: usize| format!("prompt-{n:03}");
    let limit = line(&id(0), "short").len();
    let poll = |body: String, prompts: usize| async move {
        let (server, client) = setup().await;
        let results = format!("/v1/messages/batches/{BATCH_ID}/results");
        Mock::given(path(results.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        let url = format!("{}{results}", server.uri());
        Mock::given(path(format!("/v1/messages/batches/{BATCH_ID}")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(batch_meta("ended", Some(url))),
            )
            .mount(&server)
            .await;
        // The metadata has to fit too.
        let client = client.buffer_limit(limit);
        let all = client.batch_results(BATCH_ID).await;
        let ids = (0..prompts).map(|n| id(n).parse::<Id>().unwrap());
        let pending = Pending::new(
            ids.map(|id| (id, prompt())),
            Meta::new(BATCH_ID).status(Status::Ended),
        );
        let Ok(Batch::Ready(ready)) = client.batch_poll(pending).await else {
            panic!("expected the batch to be ready");
        };
        (ready, all)
    };

    // Each is as long as may be, and the last has no line break.
    let lines: Vec<_> = (0..100).map(|n| line(&id(n), "short")).collect();
    assert!(lines.concat().len() > 50 * limit);
    let (ready, all) = poll(lines.join("\n"), 100).await;
    assert_eq!(ready.iter_ok().count(), 100);
    assert_eq!(ready.iter_missing().count(), 0);
    assert_eq!(all.unwrap().len(), 100);

    let long = line(&id(1), &"x".repeat(10 * limit));
    let body = [&line(&id(0), "short"), &long, &line(&id(2), "ok")]
        .map(|line| format!("{line}\n"));
    let (ready, all) = poll(body.concat(), 3).await;
    assert_eq!(ready.iter_ok().count(), 2);
    let missing: Vec<_> =
        ready.iter_missing().map(|(id, _)| id.to_string()).collect();
    assert_eq!(missing, [id(1)]);
    for result in [
        ready.get_result(id(1).parse().unwrap()),
        all.unwrap().get(&id(1).parse().unwrap()),
    ] {
        let result = result.unwrap();
        assert!(
            matches!(result, BatchResult::TooLong { limit: l, .. } if *l == limit),
            "{result:?}"
        );
    }

    // One that doesn't say whose it is first: nothing can name it but an error,
    // or its being missing.
    let anonymous = format!(r#"{{"result":"{}"}}"#, "x".repeat(limit));
    let body = [line(&id(0), "short"), anonymous].join("\n");
    let (ready, all) = poll(body, 2).await;
    assert_eq!(ready.iter_ok().count(), 1);
    assert_eq!(ready.iter_missing().count(), 1);
    assert!(matches!(all, Err(Error::TooLong { limit: l, .. }) if l == limit));
}

/// Nor does an error that is a result of a batch quote the key.
#[tokio::test]
async fn an_errored_batch_result_does_not_quote_the_key() {
    let (server, mut client) = setup().await;
    let key = format!("sk-ant-api03-{}", "Zq7_vR2-Xw9pLk4sTd8mY".repeat(5));
    client.credential = Key::try_from(key[..108].to_string()).unwrap().into();
    let error = error_body("api_error", &format!("got {}", &key[..108]));
    let line = json!({
        "custom_id": "a", "result": { "type": "errored", "error": error },
    });
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(line))
        .mount(&server)
        .await;
    let results = client.batch_results("b").await.unwrap();
    let result = results.get(&"a".parse().unwrap()).unwrap();
    assert!(matches!(result, BatchResult::Error(_)), "{result:?}");
    assert!(!format!("{result:?}").contains("Zq7_vR2"), "{result:?}");
}

/// Of a failed answer only what may be shown is read, whatever the limit is,
/// and the error says so.
#[tokio::test]
async fn a_long_error_body_is_not_read_whole() {
    const READ: usize = 64 * 1024;
    let error = |body: String| async {
        let (server, client) = setup().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(502).set_body_string(body))
            .mount(&server)
            .await;
        let client = client.buffer_limit(10);
        client.message(prompt()).await.unwrap_err()
    };
    let Error::NonJsonResponse { status, body, .. } =
        error("x".repeat(READ + 1)).await
    else {
        panic!("not a NonJsonResponse");
    };
    assert_eq!(status, 502);
    let says = "x... [63488 more bytes]... [not read past 65536 bytes]";
    assert!(body.ends_with(says), "{body}");

    let Error::NonJsonResponse { body, .. } = error("x".repeat(READ)).await
    else {
        panic!("not a NonJsonResponse");
    };
    assert!(body.ends_with("x... [63488 more bytes]"), "{body}");

    let long = "é".repeat(READ / 2 - 100);
    let whole = error(error_body("api_error", &long).to_string()).await;
    assert!(matches!(whole, Error::Anthropic(e) if e.message() == long));
}

/// The bug: a list was followed for as long as the server named a next page
/// that was not the one just fetched. It ends in an error, after what came.
#[tokio::test]
async fn a_list_that_goes_in_circles_ends() {
    /// Pages of one item each, with ids and cursors from these.
    async fn all(pages: fn(usize) -> (String, String)) -> Vec<(usize, Error)> {
        let (server, client) = setup().await;
        let item = |id: &str| {
            let mut file: Value = serde_json::from_str(FILE).unwrap();
            file["id"] = id.into();
            file
        };
        let n = std::sync::atomic::AtomicUsize::new(0);
        Mock::given(method("GET"))
            .respond_with(move |request: &Request| {
                // Each list starts anew.
                let query = request.url.query().unwrap_or_default();
                if !(query.contains("after_id=") || query.contains("page=")) {
                    n.store(0, std::sync::atomic::Ordering::SeqCst);
                }
                let n = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                assert!(n < 10, "it goes on");
                let (id, cursor) = pages(n);
                let page = match request.url.path() {
                    "/v1/files" => json!({
                        "data": [item(&id)], "next_page": cursor,
                    }),
                    "/v1/models" => json!({
                        "data": [{
                            "type": "model", "id": id, "display_name": "M",
                            "created_at": "2025-02-19T00:00:00Z",
                        }],
                        "has_more": true, "last_id": cursor,
                    }),
                    _ => {
                        let mut meta = batch_meta("ended", None);
                        meta["id"] = id.into();
                        json!({
                            "data": [meta], "has_more": true, "last_id": cursor,
                        })
                    }
                };
                ResponseTemplate::new(200).set_body_json(page)
            })
            .mount(&server)
            .await;

        let files: Vec<_> = client.files().collect().await;
        let batches: Vec<_> = client.batches().collect().await;
        let models = client.models().await.unwrap_err();
        let ended = |n: usize, last: Option<Error>| (n, last.unwrap());
        vec![
            ended(files.len() - 1, files.into_iter().find_map(Result::err)),
            ended(batches.len() - 1, batches.into_iter().find_map(Result::err)),
            (3, models),
        ]
    }

    for (n, error) in
        all(|n| (format!("id{n}"), format!("cursor{}", n % 2))).await
    {
        assert_eq!(n, 3, "{error}");
        assert!(error.to_string().contains("already fetched"), "{error}");
    }
    for (n, error) in
        all(|n| (format!("id{}", n % 2), format!("cursor{n}"))).await
    {
        assert_eq!(n, 3, "{error}");
        assert!(error.to_string().contains("nothing new"), "{error}");
    }
}

/// An `f32` made an `f64` has digits no one set.
#[tokio::test]
async fn numbers_are_sent_as_they_were_set() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
        .mount(&server)
        .await;
    let prompt = prompt().temperature(0.7).top_p(0.9);
    client.message(&prompt).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let body = String::from_utf8(requests[0].body.clone()).unwrap();
    assert!(body.contains(r#""temperature":0.7,"#), "{body}");
    assert!(body.contains(r#""top_p":0.9,"#), "{body}");
}

/// SSE allows a byte order mark, and it can arrive in pieces. The parser this
/// crate used before panicked at one (RUSTSEC-2026-0733).
#[tokio::test]
async fn a_stream_can_start_with_a_byte_order_mark() {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                transfer-encoding: chunked\r\n\r\n";
    let sse = THINKING_SSE.as_bytes();
    for pieces in [
        vec![&b"\xEF\xBB\xBF"[..], sse],
        vec![b"\xEF", b"\xBB\xBF", sse],
        vec![b"\xEF\xBB", &[&b"\xBF"[..], sse].concat()],
        vec![b"\xEF\xBB\xBF"],
        vec![b"\xEF"],
        vec![sse],
    ] {
        let whole = pieces.concat().ends_with(sse);
        let chunks = pieces.iter().flat_map(|piece| {
            let size = format!("{:x}\r\n", piece.len());
            [size.as_bytes(), piece, b"\r\n"].concat()
        });
        let answer: Vec<u8> =
            head.bytes().chain(chunks).chain(*b"0\r\n\r\n").collect();
        let client = Client::new(key()).unwrap();
        let client = client.base_url(raw(answer)).unwrap();
        let stream = client.stream(prompt()).await.unwrap();
        let text: Result<String, _> = stream.text().try_collect().await;
        if whole {
            assert_eq!(text.unwrap(), "27 * 453 = 12,231");
        }
    }
}

/// With the `files-api-2025-04-14` beta the list has another shape, which was
/// read as one with nothing after it.
#[tokio::test]
async fn a_list_in_the_beta_shape_is_an_error_not_a_short_list() {
    let page = |has_more: bool| {
        json!({
            "data": [serde_json::from_str::<Value>(FILE).unwrap()],
            "has_more": has_more, "first_id": "file_1", "last_id": "file_1",
        })
    };
    for has_more in [true, false] {
        let (server, client) = setup().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(page(has_more)),
            )
            .mount(&server)
            .await;
        let all = client.files().try_collect::<Vec<_>>().await;
        let one = client.files_page(files::Query::default()).await;
        if has_more {
            for error in [all.map(drop), one.map(drop)] {
                let error = error.unwrap_err().to_string();
                assert!(error.contains("next_page"), "{error}");
            }
        } else {
            // Nothing is missing.
            assert_eq!(all.unwrap().len(), 1);
            assert_eq!(one.unwrap().len(), 1);
        }
    }
}

/// However a 200 to a request for a stream falls short of a whole message,
/// there is exactly one error to say so.
#[tokio::test]
async fn a_stream_that_falls_short_ends_in_one_error() {
    use misanthropic::stream;

    enum Says {
        Unfinished,
        Broken,
        Api,
    }

    let (cut, _) = THINKING_SSE.split_at(THINKING_SSE.len() / 2);
    let cut = &cut[..cut.rfind("event:").unwrap()];
    let bom = format!("\u{feff}{cut}");
    let busy = error_body("overloaded_error", "busy");
    let failed = format!("{cut}event: error\ndata: {busy}\n\n");
    let long = THINKING_SSE.len();
    for (headers, body, says) in [
        // The connection was closed cleanly: at once, or midway.
        ("content-type: text/event-stream", "", Says::Unfinished),
        ("content-type: text/event-stream", cut, Says::Unfinished),
        ("content-type: text/event-stream", &bom, Says::Unfinished),
        // What isn't a stream, and doesn't say so by its type.
        ("content-type: text/plain", "Try later", Says::Unfinished),
        ("x-no: type", MESSAGE, Says::Unfinished),
        // It was cut off, or the API said why: once is enough.
        (&format!("content-length: {long}"), cut, Says::Broken),
        ("content-type: text/event-stream", &failed, Says::Api),
    ] {
        let base = raw(format!(
            "HTTP/1.1 200 OK\r\nconnection: close\r\n{headers}\r\n\r\n{body}"
        ));
        let client = Client::new(key()).unwrap().base_url(base).unwrap();
        let stream = client.stream(prompt()).await.unwrap();
        let mut items: Vec<_> = stream.collect().await;
        let last = items.pop().expect("an item").unwrap_err();
        assert!(items.iter().all(Result::is_ok), "{items:?}");
        assert_eq!(items.is_empty(), !body.contains("message_start"));
        let right = match says {
            Says::Unfinished => matches!(last, stream::Error::Unfinished),
            Says::Broken => matches!(last, stream::Error::Stream { .. }),
            Says::Api => matches!(last, stream::Error::Anthropic { .. }),
        };
        assert!(right, "{headers}: {last:?}");
    }
}

/// An error a gateway sends with a 200 says when to try again as any does.
#[tokio::test]
async fn an_error_with_a_200_keeps_its_retry_headers() {
    let (server, client) = setup().await;
    let body = error_body("api_error", "busy").to_string();
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("retry-after", "7")
                .insert_header("x-should-retry", "false")
                .set_body_raw(body, "application/json"),
        )
        .mount(&server)
        .await;
    for error in [
        client.message(prompt()).await.map(drop),
        client.stream(prompt()).await.map(drop),
    ] {
        let error = error.unwrap_err();
        let wait = Some(std::time::Duration::from_secs(7));
        assert_eq!(error.retry_after(), wait, "{error:?}");
        assert!(!error.is_retryable(), "{error:?}");
    }
}
