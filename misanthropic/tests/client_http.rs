//! Offline tests of [`Client`]'s HTTP path: a local [`wiremock`] server stands
//! in for the API (via [`Client::base_url`]) and replays captured wire
//! fixtures, so request building, headers, error mapping, and SSE parsing
//! run on every commit without a key. The live suite still guards the wire
//! itself; this guards everything between it and the caller.
#![cfg(all(feature = "client", feature = "batch"))]

use futures::TryStreamExt;
use misanthropic::{
    Beta, CachedPrompt, Client, Prompt, Transport,
    batch::{Batch, BatchResult, Id, Meta, Pending, Stats, Status},
    client::{AnthropicError, Error},
    files::{self, Upload},
    page::Query,
    prompt::message::Role,
    stream::FilterExt,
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
        Error::Anthropic(AnthropicError::Overloaded {
            retry_after: None,
            ..
        })
    ));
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
        Error::NonJsonResponse { status, body } => {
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
    ] {
        assert!(!body.contains_key(field), "{field} reached count_tokens");
    }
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
    assert_eq!(pending.meta().id, BATCH_ID);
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
    assert_eq!(batches.try_next().await.unwrap().unwrap().id, BATCH_A);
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
    assert_eq!(page[0].id, BATCH_B);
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
    assert_eq!(client.batch_delete(BATCH_A).await.unwrap().id, BATCH_A);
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
    assert!(matches!(
        client.batch_results(BATCH_B).await.unwrap_err(),
        Error::Parse(_)
    ));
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
        Error::NoBatchResults { id } if id == BATCH_ID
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
    // By their JSON: `StopReason` is `PartialEq` only with `partial-eq`.
    assert_eq!(
        serde_json::to_value(back.stop_details.unwrap().kind).unwrap(),
        serde_json::to_value(message.stop_details.unwrap().kind).unwrap()
    );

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

    // An id is one path segment, whatever is in it.
    client.file("../models").await.unwrap_err();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.last().unwrap().url.path(), "/v1/files/..%2Fmodels");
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
