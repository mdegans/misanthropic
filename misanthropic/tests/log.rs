//! What the client logs. In its own binary, because the logger is global to
//! the process.
#![cfg(all(feature = "batch", feature = "client", feature = "log"))]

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
        // Before the lock, as it may panic.
        let line = record.args().to_string();
        LOGGED.lock().unwrap().push_str(&line);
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
    // The ping, and the error for an end without `message_stop`.
    assert_eq!(stream.collect::<Vec<_>>().await.len(), 2);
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

/// Neither token of a federation is logged, whether the exchange works or the
/// server quotes the identity token in what it answers.
#[tokio::test]
async fn no_federated_token_is_logged() {
    use misanthropic::federation::{Federation, IdentityToken};
    use wiremock::matchers::path;

    capture();

    const JWT: &str =
        "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ0ZXN0In0.c2lnbmVkLWJ5LW5vYm9keQ";
    const ACCESS: &str = "sk-ant-oat01-not-to-be-logged";
    let api = MockServer::start().await;
    for (status, body) in [
        (502, format!("<html>{JWT}</html>")),
        (
            400,
            format!(
                r#"{{"type": "error", "error": {{
                "type": "invalid_request_error", "message": "{JWT}"}}}}"#
            ),
        ),
        (200, ACCESS.to_string()),
        (
            200,
            format!(
                r#"{{"access_token": "{ACCESS}", "token_type": "Bearer",
                "expires_in": 600, "scope": "{JWT}"}}"#
            ),
        ),
    ] {
        Mock::given(path("/v1/oauth/token"))
            .respond_with(
                ResponseTemplate::new(status)
                    .set_body_string(body)
                    .insert_header("request-id", JWT),
            )
            .up_to_n_times(1)
            .mount(&api)
            .await;
    }
    // The server logs a request that it has no answer to.
    Mock::given(path("/v1/oauth/token"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&api)
        .await;
    Mock::given(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_string(include_str!(
            "../test/data/system_after_server_tool.response.json"
        )))
        .mount(&api)
        .await;
    let identity = IdentityToken::from_fn(|| async {
        Ok::<_, std::io::Error>(JWT.to_string())
    });
    // A new one each time, as one that was refused does not ask again at once.
    let client = || {
        let federation =
            Federation::new("fdrl_logged", "org", identity.clone());
        Client::from_credential(federation.base_url(api.uri()).unwrap())
            .base_url(api.uri())
            .unwrap()
    };
    for _ in 0..3 {
        client().message(Prompt::user("Hi.")).await.unwrap_err();
    }
    client().message(Prompt::user("Hi.")).await.unwrap();
    // One in the place of the rule's id.
    let pasted = Federation::new(JWT, "org", identity.clone());
    let pasted = pasted.base_url(api.uri()).unwrap();
    Client::from_credential(pasted)
        .credential
        .key()
        .await
        .unwrap_err();

    let logged = LOGGED.lock().unwrap();
    assert!(logged.contains("under fdrl_logged"), "{logged}");
    assert!(
        logged.contains("Could not renew the access token"),
        "{logged}"
    );
    assert!(logged.contains("Got an access token for 600 s"), "{logged}");
    for secret in [JWT, ACCESS] {
        for run in secret.as_bytes().windows(8) {
            let run = std::str::from_utf8(run).unwrap();
            assert!(!logged.contains(run), "{run} in {logged}");
        }
    }
}

/// A server that shows what it was sent does not get the credential into an
/// error or the log, whatever kind it is and wherever it is shown.
#[tokio::test]
async fn an_echoed_credential_is_left_out() {
    use futures::StreamExt;
    use misanthropic::Key;
    use wiremock::matchers::path;

    capture();

    // Made up. Runs of each are in the answers and nowhere else.
    let secret = "Zq7_vR2-Xw9pLk4sTd8mYb3n";
    let api_key = format!("sk-ant-api03-{}", secret.repeat(4));
    let api_key = api_key[..108].to_string();
    let bearer = format!("sk-ant-oat01-{secret}");
    for key in [
        Key::try_from(api_key.clone()).unwrap(),
        Key::bearer(bearer.clone()).unwrap(),
    ] {
        let api = MockServer::start().await;
        let client = Client::from_key(key).base_url(api.uri()).unwrap();
        let used = String::from_utf8(
            client.credential.key().await.unwrap().read().to_vec(),
        )
        .unwrap();
        let error = |kind: &str, message: &str, id: &str| {
            format!(
                r#"{{"type": "error", "request_id": "{id}", "error":
                {{"type": "{kind}", "message": "{message}",
                "details": {{"error_code": "{id}", "deep": ["{id}"]}}}}}}"#
            )
        };
        let escaped: String =
            used.bytes().map(|byte| format!("\\u{byte:04x}")).collect();
        let part = &used[20..30];
        let answers = [
            (400, error("invalid_request_error", &used, "x")),
            (400, error("invalid_request_error", &escaped, "x")),
            (400, error("invalid_request_error", "m", &used)),
            (418, error(&used, "m", "x")),
            (
                400,
                error("invalid_request_error", &format!("..{part}.."), "x"),
            ),
            (502, format!("<html>authorization: {used}</html>")),
            (502, format!("<html>{part}</html>")),
            (200, format!("\"{used}\"")),
            (200, format!("\"{escaped}\"")),
            (200, format!(r#"{{"id": {{"{used}": 1}}}}"#)),
            (200, format!("not JSON: {used}")),
        ];
        let mut shown = vec![];
        for (status, body) in answers {
            let answer = ResponseTemplate::new(status)
                .insert_header("request-id", used.as_str())
                .insert_header("anthropic-workspace-id", used.as_str())
                .insert_header("anthropic-ratelimit-requests-limit", part)
                .set_body_string(body);
            api.reset().await;
            Mock::given(wiremock::matchers::any())
                .respond_with(answer)
                .mount(&api)
                .await;
            let hi = || Prompt::user("Hi.");
            // Every way a body is read.
            let mut errors = vec![
                client.message(hi()).await.unwrap_err(),
                client.count_tokens(hi()).await.unwrap_err(),
                client.models().await.unwrap_err(),
                client.delete_file("f").await.unwrap_err(),
                client.batch([hi()]).await.unwrap_err(),
                client.batch_results("b").await.unwrap_err(),
            ];
            if status != 200 {
                errors.extend(client.stream(hi()).await.err());
            }
            for error in errors {
                let json = serde_json::to_string(&error).unwrap();
                shown.push(format!("{error} {error:?} {json}"));
            }
        }

        // In a stream, which is a success until it is not.
        let sse = |data: &str| format!("event: {used}\ndata: {data}\n\n");
        for data in [
            error("overloaded_error", &used, &used).replace('\n', ""),
            format!("\"{used}\""),
            format!(r#"{{"type": "ping", "x": "{used}"}}"#),
        ] {
            api.reset().await;
            Mock::given(path("/v1/messages"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("request-id", used.as_str())
                        .set_body_raw(sse(&data), "text/event-stream"),
                )
                .mount(&api)
                .await;
            let mut stream = client.stream(Prompt::user("Hi.")).await.unwrap();
            shown.push(format!("{:?}", stream.meta()));
            while let Some(event) = stream.next().await {
                if let Err(error) = event {
                    shown.push(format!("{error} {error:?}"));
                }
            }
        }

        shown.push(LOGGED.lock().unwrap().clone());
        let secret = &used[13..];
        for text in shown {
            for run in secret.as_bytes().windows(8) {
                let run = std::str::from_utf8(run).unwrap();
                assert!(!text.contains(run), "{run} in {text}");
            }
        }
    }
    let logged = LOGGED.lock().unwrap();
    assert!(logged.contains("[left out: it quotes a secret]"));
}

/// Nor is a key in the query of the base URL.
#[tokio::test]
async fn no_key_in_a_query_is_logged() {
    capture();
    let api = MockServer::start().await;
    let base = format!("{}/keyed?code=QUERYS3CRET0123456789", api.uri());
    let client = Client::new("k".repeat(108))
        .unwrap()
        .base_url(base)
        .unwrap();
    client.message(Prompt::user("Hi.")).await.unwrap_err();
    client.models().await.unwrap_err();
    let logged = LOGGED.lock().unwrap();
    // The mock server logs what it got, so not by the key alone.
    let base = format!("({}/keyed/v1/", api.uri());
    for line in [
        format!("POST{base}messages?code=%5BREDACTED%5D)"),
        format!("GET{base}models?code=%5BREDACTED%5D&limit=1000)"),
    ] {
        assert!(logged.contains(&line), "{line} not in {logged}");
    }
}

/// The public start of a credential is no secret, and a message that names it
/// helps.
#[tokio::test]
async fn a_message_about_credentials_is_shown() {
    let api = MockServer::start().await;
    let message = "x-api-key: expected sk-ant-api03-..., not sk-ant-oat01-...";
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_string(format!(
            r#"{{"type": "error", "error": {{
            "type": "invalid_request_error", "message": "{message}"}}}}"#
        )))
        .mount(&api)
        .await;
    let key = format!("sk-ant-api03-{}", "Zq7_vR2-Xw9pLk4sTd8mY".repeat(5));
    let client = Client::new(key[..108].to_string())
        .unwrap()
        .base_url(api.uri())
        .unwrap();
    let error = client.message(Prompt::user("Hi.")).await.unwrap_err();
    assert!(error.to_string().contains(message), "{error}");
}

/// An error of a source's own that panics when it is shown, which the client
/// does to log it, leaves no one waiting.
#[tokio::test]
async fn an_error_that_panics_hangs_no_one() {
    use std::time::Duration;

    use futures::{channel::oneshot, future::join_all};
    use misanthropic::{
        Credential, Key,
        credential::{AccessToken, BoxError, Error, Source},
    };

    #[derive(Debug)]
    struct Unshowable;

    impl std::fmt::Display for Unshowable {
        fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result {
            panic!("can't be shown");
        }
    }

    impl std::error::Error for Unshowable {}

    /// Fails the first time, once told to.
    struct Fails(Mutex<Option<oneshot::Receiver<()>>>);

    #[async_trait::async_trait]
    impl Source for Fails {
        async fn token(&self) -> Result<AccessToken, BoxError> {
            let first = self.0.lock().unwrap().take();
            if let Some(told) = first {
                told.await?;
                return Err(Unshowable.into());
            }
            let key = Key::bearer("token".into())?;
            Ok(AccessToken::new(key, Duration::from_secs(600)))
        }
    }

    capture();
    let (tell, told) = oneshot::channel();
    let credential = Credential::from(Fails(Mutex::new(Some(told))));
    let tasks: Vec<_> = (0..4)
        .map(|_| {
            let credential = credential.clone();
            tokio::spawn(async move { credential.key().await })
        })
        .collect();
    // Until all wait.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    tell.send(()).unwrap();
    let limit = Duration::from_secs(5);
    let all = tokio::time::timeout(limit, join_all(tasks)).await;
    for result in all.expect("no one is left waiting") {
        let error = result.unwrap().unwrap_err();
        assert!(matches!(*error, Error::Panicked));
    }
    credential.key().await.unwrap();
}

/// Not even of a URL that is refused for having one, by any kind of request.
#[tokio::test]
async fn no_login_in_a_url_is_logged() {
    capture();
    let api = MockServer::start().await;
    let base = api.uri().replace("://", "://someone:l0g1n-s3cret@");
    for client in [
        Client::new("k".repeat(108)).unwrap(),
        Client::bearer("not-a-token".into()).unwrap(),
    ] {
        let client = client.base_url(&base).unwrap();
        let hi = || Prompt::user("Hi.");
        client.message(hi()).await.unwrap_err();
        client.models().await.unwrap_err();
        client.delete_file("f").await.unwrap_err();
        client.batch_cancel("b").await.unwrap_err();
        let upload = misanthropic::files::Upload::new("a.txt", "hello");
        client.upload_file(upload).await.unwrap_err();
        let skill = || {
            let file = ("s/SKILL.md", "---\nname: s\n---");
            misanthropic::skills::Files::from([file])
        };
        client.create_skill(skill()).await.unwrap_err();
        client.create_skill_version("s", skill()).await.unwrap_err();
    }
    let logged = LOGGED.lock().unwrap();
    assert!(logged.contains(&format!("POST({}/v1/files)", api.uri())));
    assert!(!logged.contains("l0g1n-s3cret"), "{logged}");
}
