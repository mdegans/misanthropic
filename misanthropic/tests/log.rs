//! What the client logs. In its own binary, because the logger is global to
//! the process.
#![cfg(all(feature = "client", feature = "log"))]

use std::sync::Mutex;

use misanthropic::{Client, Prompt, tool::McpServer};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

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
