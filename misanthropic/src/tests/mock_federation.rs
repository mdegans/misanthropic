//! [`MockFederation`]: a local stand-in for the token endpoint and the API,
//! and an identity token on disk, for offline tests of a [`Federation`].
//!
//! It answers what a test scripts and **verifies nothing**: not a signature
//! (the tokens it mints have none), a claim, or that a token is used once.
//! What it was sent is for the test to check. Time is the test's too:
//! `client.credential.advance(…)`.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Serialize;
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{header, method, path},
};

use crate::{
    Client, Federation, client::AnthropicError, federation::IdentityToken,
};

/// An access token. Made up, as all are here.
pub(crate) const ACCESS: &str = "sk-ant-oat01-not-a-real-token";

const MESSAGE: &str =
    include_str!("../../test/data/system_after_server_tool.response.json");

/// The [documented answer] to an exchange: this token, for `secs`.
///
/// [documented answer]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#token-exchange-response>
pub(crate) fn granted(token: &str, secs: u64) -> ResponseTemplate {
    #[derive(Serialize)]
    struct Granted<'a> {
        access_token: &'a str,
        token_type: &'static str,
        expires_in: u64,
        scope: &'static str,
    }
    ResponseTemplate::new(200).set_body_json(Granted {
        access_token: token,
        token_type: "Bearer",
        expires_in: secs,
        scope: "workspace:inference",
    })
}

/// An error of the API's.
fn error(status: u16, kind: &'static str, message: &str) -> ResponseTemplate {
    #[derive(Serialize)]
    struct Body {
        r#type: &'static str,
        error: AnthropicError,
        request_id: &'static str,
    }
    ResponseTemplate::new(status)
        .insert_header("request-id", "req_mock")
        .set_body_json(Body {
            r#type: "error",
            error: AnthropicError::new(kind, message),
            request_id: "req_mock",
        })
}

/// Every denial of the endpoint's, and what the API says of a bad token.
pub(crate) fn denied() -> ResponseTemplate {
    error(401, "authentication_error", "Authentication failed")
}

/// The endpoint could not read the request.
pub(crate) fn malformed() -> ResponseTemplate {
    error(400, "invalid_request_error", "Malformed id")
}

/// The API does not let this token do that.
pub(crate) fn out_of_scope() -> ResponseTemplate {
    error(403, "permission_error", "Not in the token's scope")
}

/// To the same path at another `host`.
pub(crate) fn redirect(status: u16, host: &str) -> ResponseTemplate {
    let to = format!("{host}{}", Federation::PATH);
    ResponseTemplate::new(status).insert_header("location", to.as_str())
}

/// See the [module](self).
pub(crate) struct MockFederation {
    server: MockServer,
    identity: tempfile::NamedTempFile,
    minted: AtomicU64,
}

impl MockFederation {
    /// Start one, with a first identity token on disk.
    pub(crate) async fn start() -> Self {
        let mock = Self {
            server: MockServer::start().await,
            identity: tempfile::NamedTempFile::new().unwrap(),
            minted: AtomicU64::new(0),
        };
        mock.rotate();
        mock
    }

    /// A token shaped like a real one, with claims of its own and **no
    /// signature**: only something that doesn't verify takes it.
    fn mint(&self) -> String {
        #[derive(Serialize)]
        struct Header {
            alg: &'static str,
            kid: &'static str,
            typ: &'static str,
        }
        #[derive(Serialize)]
        struct Claims {
            iss: &'static str,
            sub: &'static str,
            aud: &'static str,
            iat: u64,
            exp: u64,
            jti: String,
        }
        fn part(value: impl Serialize) -> String {
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&value).unwrap())
        }
        let iat = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let n = self.minted.fetch_add(1, Ordering::Relaxed);
        [
            part(Header {
                alg: "ES256",
                kid: "mock",
                typ: "JWT",
            }),
            part(Claims {
                iss: "https://issuer.example",
                sub: "system:serviceaccount:mock:worker",
                aud: "https://api.anthropic.com",
                iat,
                exp: iat + 600,
                jti: format!("mock-{n}"),
            }),
            part("this is not a signature"),
        ]
        .join(".")
    }

    /// Replace the identity token on disk with a new one, and return it.
    pub(crate) fn rotate(&self) -> String {
        let token = self.mint();
        // With the newline a shell would leave.
        self.write(&format!("{token}\n"));
        token
    }

    /// Put anything in the identity token's file.
    pub(crate) fn write(&self, contents: &str) {
        std::fs::write(self.identity.path(), contents).unwrap();
    }

    /// The identity token on disk.
    pub(crate) fn identity_token(&self) -> String {
        let token = std::fs::read_to_string(self.identity.path()).unwrap();
        token.trim().into()
    }

    /// Where that is.
    #[cfg(unix)] // As is the only test that needs it.
    pub(crate) fn path(&self) -> &std::path::Path {
        self.identity.path()
    }

    pub(crate) fn uri(&self) -> String {
        self.server.uri()
    }

    /// One that reads the file and asks this server.
    pub(crate) fn federation(&self) -> Federation {
        Federation::new(
            "fdrl_mock",
            "00000000-0000-0000-0000-000000000000",
            IdentityToken::file(self.identity.path()),
        )
        .base_url(self.uri())
        .unwrap()
    }

    /// A client of this server's, with [`Self::federation`].
    pub(crate) fn client(&self) -> Client {
        self.client_of(self.federation())
    }

    /// A client of this server's.
    pub(crate) fn client_of(&self, federation: Federation) -> Client {
        Client::from_credential(federation)
            .base_url(self.uri())
            .unwrap()
    }

    /// Answer one more exchange with this, after those scripted before.
    /// `set_delay` makes it slow.
    pub(crate) async fn exchange(&self, answer: ResponseTemplate) {
        Mock::given(method("POST"))
            .and(path(Federation::PATH))
            .respond_with(answer)
            .up_to_n_times(1)
            .mount(&self.server)
            .await;
    }

    /// Answer messages that have this access token.
    pub(crate) async fn accept(&self, token: &str) {
        Mock::given(path("/v1/messages"))
            .and(header("authorization", format!("Bearer {token}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_string(MESSAGE))
            .mount(&self.server)
            .await;
    }

    /// Answer every request to `to` that nothing before answers.
    pub(crate) async fn answer(&self, to: &str, answer: ResponseTemplate) {
        Mock::given(path(to))
            .respond_with(answer)
            .mount(&self.server)
            .await;
    }

    /// Forget the script, and what was sent.
    pub(crate) async fn reset(&self) {
        self.server.reset().await;
    }

    /// Every request so far.
    pub(crate) async fn requests(&self) -> Vec<Request> {
        self.server.received_requests().await.unwrap()
    }

    /// Those to this path.
    pub(crate) async fn sent(&self, to: &str) -> Vec<Request> {
        let mut requests = self.requests().await;
        requests.retain(|request| request.url.path() == to);
        requests
    }

    /// The bodies of the exchanges.
    pub(crate) async fn exchanges(&self) -> Vec<serde_json::Value> {
        self.sent(Federation::PATH)
            .await
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect()
    }

    /// The access token of each message request, none of which may have an API
    /// key.
    pub(crate) async fn tokens_sent(&self) -> Vec<String> {
        self.sent("/v1/messages")
            .await
            .iter()
            .map(|request| {
                assert!(!request.headers.contains_key("x-api-key"));
                let value = request.headers["authorization"].to_str().unwrap();
                value.strip_prefix("Bearer ").unwrap().into()
            })
            .collect()
    }
}
