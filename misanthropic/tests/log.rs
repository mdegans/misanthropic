//! What the client logs. In its own binary, because the logger is global to
//! the process.
#![cfg(all(feature = "client", feature = "log"))]

use std::sync::Mutex;

use futures::StreamExt;
use misanthropic::{
    Client, Prompt,
    prompt::{FallbackCredit, ResumptionToken},
    tool::McpServer,
};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

static LOGGED: Mutex<String> = Mutex::new(String::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        LOGGED.lock().unwrap().push_str(&record.args().to_string());
    }

    fn flush(&self) {}
}

fn capture() {
    // Taken already if the other test ran first.
    let _ = log::set_logger(&Capture);
    log::set_max_level(log::LevelFilter::Trace);
}

/// A rate limit that can't be read is `None`, and says so, even where no part
/// of it is text.
#[test]
fn an_unreadable_header_is_logged() {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

    capture();
    let headers: HeaderMap = ["limit", "remaining", "reset"]
        .map(|part| format!("anthropic-ratelimit-requests-{part}"))
        .into_iter()
        .chain(["request-id".into()])
        .map(|name| {
            (
                HeaderName::try_from(name).unwrap(),
                HeaderValue::from_bytes(b"\xff").unwrap(),
            )
        })
        .collect();
    let meta = misanthropic::response::Meta::from(&headers);
    assert_eq!(meta, misanthropic::response::Meta::default());
    let logged = LOGGED.lock().unwrap();
    for warning in [
        "Ignored rate limit headers `anthropic-ratelimit-requests-*`",
        "Ignored header `request-id`",
    ] {
        assert!(logged.contains(warning), "{logged}");
    }
}

/// An MCP server's token must reach the API and never the log.
#[tokio::test]
async fn the_token_is_sent_and_not_logged() {
    capture();

    const TOKEN: &str = "not-a-real-token";
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/system_after_server_tool.response.json"
        )))
        .mount(&api)
        .await;
    let client = Client::new("k".repeat(108))
        .unwrap()
        .base_url(api.uri())
        .unwrap();
    let prompt = Prompt::user("Hi.").add_mcp_server(
        McpServer::new("wiki", "https://mcp.example.com/s3cret")
            .authorization_token(TOKEN.to_string()),
    );
    client.message(&prompt).await.unwrap();
    client.count_tokens(&prompt).await.unwrap_err();

    let requests = api.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert!(String::from_utf8_lossy(&request.body).contains(TOKEN));
    }
    let logged = LOGGED.lock().unwrap();
    assert!(logged.contains("https://mcp.example.com/"), "{logged}");
    assert!(!logged.contains(TOKEN), "{logged}");
    assert!(!logged.contains("s3cret"), "{logged}");
}

/// Every kind of secret, in every line that logs a body: what is sent, what
/// comes back whole, in a stream or as lines, and what does not parse.
#[tokio::test]
async fn no_secret_is_logged_in_any_body() {
    capture();

    const SECRET: &str = "z3cret";
    const TOKENS: &str = r#""token":"z3cret","fallback_credit_token":"z3cret",
        "access_token":"z3cret","assertion" : "z3cret""#;

    let api = MockServer::start().await;
    let reply = |at: &'static str, status, body: String| {
        Mock::given(path(at))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&api)
    };
    let message =
        include_str!("../test/data/system_after_server_tool.response.json")
            .replacen('{', &format!("{{{TOKENS},"), 1);
    reply("/whole", 200, message).await;
    reply("/cut", 200, format!("{{{TOKENS}")).await;
    reply("/v1/models", 200, format!("{{\"data\":1,{TOKENS}}}")).await;
    reply("/proxy", 502, format!("<pre>{{{TOKENS}}}</pre>")).await;
    let event = format!("{{\"type\":\"ping\",{TOKENS}}}").replace('\n', "");
    reply("/stream", 200, format!("event: ping\ndata: {event}\n\n")).await;

    let client = Client::new("k".repeat(108))
        .unwrap()
        .base_url(api.uri())
        .unwrap();
    let prompt = Prompt::user("Hi.")
        .add_mcp_server(
            McpServer::new("a", "https://z3cret@mcp.example.com/z3cret?z3cret")
                .authorization_token(SECRET.to_string()),
        )
        .fallback_credit_token(FallbackCredit::from(SECRET).best_effort())
        .resumption(ResumptionToken::from(SECRET));

    let url = |at: &str| format!("{}/{at}", api.uri());
    client.request_custom(&prompt, url("whole")).await.unwrap();
    client
        .request_custom(&prompt, url("cut"))
        .await
        .err()
        .unwrap();
    client
        .request_custom(&prompt, url("proxy"))
        .await
        .err()
        .unwrap();
    client.models().await.unwrap_err();
    let stream = client
        .request_custom(prompt.stream(), url("stream"))
        .await
        .unwrap()
        .into_stream()
        .unwrap();
    assert_eq!(stream.collect::<Vec<_>>().await.len(), 1);
    // As a token endpoint's request has it.
    let body: serde_json::Value =
        serde_json::from_str(&format!("{{\"via\":\"exchange\",{TOKENS}}}"))
            .unwrap();
    client.post_raw(url("proxy"), body).await.unwrap();

    for request in api.received_requests().await.unwrap() {
        let sent = String::from_utf8_lossy(&request.body);
        assert!(request.method == "GET" || sent.contains(SECRET), "{sent}");
    }
    let logged = LOGGED.lock().unwrap();
    assert!(!logged.contains(SECRET), "{logged}");
    // And each of the lines is there.
    for line in [
        "https://mcp.example.com/[REDACTED]",
        "RECV:",
        "RECV:Stream",
        "ERROR:Could not parse response::Message",
        "ERROR:Could not parse model::Models",
        "ERROR:non-JSON error body (status 502)",
        "Event: ping: {",
        "\"via\": \"exchange\"",
    ] {
        assert!(logged.contains(line), "{line} not in {logged}");
    }
}
