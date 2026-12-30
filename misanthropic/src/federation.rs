//! [Workload Identity Federation]: authenticate with a short-lived token from
//! your own identity provider (Kubernetes, GitHub Actions, a cloud, …), with
//! no API key to keep.
//!
//! ```rust,no_run
//! use misanthropic::{
//!     Client, Prompt,
//!     federation::{Federation, IdentityToken},
//! };
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let client = Client::from_credential(
//!     Federation::new(
//!         "fdrl_...",
//!         "00000000-0000-0000-0000-000000000000",
//!         IdentityToken::file("/var/run/secrets/anthropic.com/token"),
//!     )
//!     .workspace_id("wrkspc_..."),
//! );
//!
//! println!("{}", client.message(Prompt::user("Hi!")).await?);
//! # Ok(())
//! # }
//! ```
//!
//! A [`Federation`] exchanges the [`IdentityToken`] for an access token, at
//! the first request and again before each token runs out. It fetches a new
//! identity token every time, as one that has a `jti` is good for a single
//! exchange: the file must hold a new one by then. An organization admin sets
//! up the issuer, the service account and the rule [in the Console][setup].
//!
//! Nothing here reads the environment. Pass on what you read from the
//! variables your platform sets.
//!
//! ## When it fails
//!
//! A request gets [`client::Error::Credential`], with a [`credential::Error`]
//! that says why, and nothing is sent: no other credential is tried. Every
//! denial looks the same, and its reason is only in the
//! [authentication history]. A
//! [`Permission`](crate::client::AnthropicError::Permission) error (403) of
//! the request itself means the rule's [scope] does not cover that endpoint.
//!
//! ## Trying it out
//!
//! The `federation_check` example makes one exchange and one tiny request with
//! a setup of yours, and says what was granted. To test offline, give
//! [`Federation::base_url`] a mock server on a loopback host.
//!
//! [Workload Identity Federation]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation>
//! [setup]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation#set-up-federation>
//! [authentication history]: <https://platform.claude.com/keys/workload-identity?tab=history>
//! [scope]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#oauth-scopes>
//! [`client::Error::Credential`]: crate::client::Error::Credential
//! [`credential::Error`]: crate::credential::Error

use std::{
    borrow::Cow,
    collections::VecDeque,
    fs::{self, File},
    future::Future,
    io::{ErrorKind, Read},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    pin::pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Either, select},
};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    Client, Key, WorkspaceId,
    account::string_id,
    client,
    credential::{AccessToken, BoxError, Error, Refusal, Source},
    key::{self, Token, shares},
};

string_id! {
    /// The id (`fdrl_…`) of a [federation rule], which says whose identity
    /// tokens are accepted and what they are exchanged for.
    ///
    /// [federation rule]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation#federation-rules>
    FederationRuleId
}

string_id! {
    /// The id (a UUID) of an organization, from the Console's
    /// [Organization](https://platform.claude.com/settings/organization) page.
    OrganizationId
}

string_id! {
    /// The id (`svac_…`) of a [service account]: whom a federated token acts
    /// as.
    ///
    /// [service account]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation#service-accounts>
    ServiceAccountId
}

/// The longest identity token the API [takes], in bytes.
///
/// [takes]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#jwt-verification>
pub const MAX_IDENTITY_TOKEN_LEN: usize = 16 * 1024;

/// The [longest] a token lives, which is a rule's to set. One that is said to
/// live longer is renewed as if it did not.
///
/// [longest]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#resource-fields>
pub const MAX_LIFETIME: Duration = Duration::from_secs(86_400);

/// The longest answer to an exchange that is read: many times a real one.
const MAX_ANSWER_LEN: usize = 64 * 1024;

/// The longest access token that is taken. It has to fit in a header, and 8 KiB
/// is what servers commonly allow for all of them.
const MAX_ACCESS_TOKEN_LEN: usize = 8 * 1024;

/// How long an exchange may take, with fetching the identity token. A request
/// can wait for this long for a new token while the old one is still good.
const TIMEOUT: Duration = Duration::from_secs(30);

/// A [`Source`] of access tokens by [Workload Identity Federation]. Give it to
/// [`Client::from_credential`]; see the [module](self) for an example.
///
/// It has connections of its own, not [`Client::inner`]'s, so that no redirect
/// policy set there can send an identity token to another host.
///
/// [Workload Identity Federation]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation>
/// [`Client::from_credential`]: crate::Client::from_credential
/// [`Client::inner`]: crate::Client::inner
#[derive(Clone)]
pub struct Federation {
    rule: FederationRuleId,
    organization: OrganizationId,
    identity: IdentityToken,
    service_account: Option<ServiceAccountId>,
    workspace: Option<WorkspaceId>,
    url: Url,
    http: reqwest::Client,
    timeout: Duration,
}

impl Federation {
    /// Default URL of the [token exchange].
    ///
    /// [token exchange]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#token-exchange-request>
    pub const TOKEN_URL: &'static str =
        "https://api.anthropic.com/v1/oauth/token";
    #[cfg(test)]
    pub(crate) const PATH: &'static str = "/v1/oauth/token";

    /// Exchange identity tokens under this rule of this organization.
    ///
    /// # Panics
    ///
    /// As [`Client::from_credential`](crate::Client::from_credential) does.
    pub fn new<R, O>(rule: R, organization: O, identity: IdentityToken) -> Self
    where
        R: Into<FederationRuleId>,
        O: Into<OrganizationId>,
    {
        Self {
            rule: rule.into(),
            organization: organization.into(),
            identity,
            service_account: None,
            workspace: None,
            url: token_url(),
            http: http(Client::http_builder()),
            timeout: TIMEOUT,
        }
    }

    /// The workspace the tokens are for. Needed if the rule covers more than
    /// one: without it, the exchange is then denied.
    ///
    /// The token belongs to it, so there is no need for
    /// [`Client::workspace_id`](crate::Client::workspace_id) too.
    pub fn workspace_id<W>(mut self, id: W) -> Self
    where
        W: Into<WorkspaceId>,
    {
        self.workspace = Some(id.into());
        self
    }

    /// The service account the tokens act as. The rule decides that, so this
    /// is never needed, and the exchange is denied if it is not the rule's.
    pub fn service_account_id<S>(mut self, id: S) -> Self
    where
        S: Into<ServiceAccountId>,
    {
        self.service_account = Some(id.into());
        self
    }

    /// Make the exchange at another host, such as a gateway, or under its
    /// path, as [`Client::base_url`](crate::Client::base_url) does for
    /// requests. That one does **not** change this: a host is sent identity
    /// tokens only if you name it here.
    ///
    /// It must be `https`. Plain `http` is an error but for a loopback host
    /// (`localhost`, `127.0.0.1`, `[::1]`), which is for tests, and for which
    /// the system's proxy settings are ignored. Nor can it have a user name or
    /// a password.
    ///
    /// # Panics
    ///
    /// As [`Self::new`] does.
    pub fn base_url(
        mut self,
        base: impl reqwest::IntoUrl,
    ) -> Result<Self, Error> {
        let base = base
            .into_url()
            .map_err(|error| Error::InvalidUrl(error.without_url()))?;
        if client::has_login(&base) {
            return Err(Error::UrlLogin);
        }
        let http = match base.scheme() {
            "https" => Client::http_builder(),
            _ if client::is_loopback_http(&base) => client::loopback_http(),
            _ => {
                return Err(Error::InsecureUrl {
                    origin: base.origin().ascii_serialization(),
                });
            }
        };
        self.http = self::http(http);
        // Not from the last one, whose path it would add to.
        self.url = client::rebase(&base, &token_url());
        Ok(self)
    }

    async fn exchange(&self) -> Result<AccessToken, Error> {
        within(self.timeout, self.fetch_and_exchange()).await
    }

    async fn fetch_and_exchange(&self) -> Result<AccessToken, Error> {
        #[cfg(feature = "log")]
        log::debug!(
            "Exchanging an identity token under {}",
            shown(self.rule.as_str())
        );

        let assertion = self.identity.fetch().await?;
        let http = |error: reqwest::Error| Error::Http(error.without_url());
        let mut response = self
            .http
            .post(self.url.clone())
            .json(&Exchange {
                grant_type: GRANT_TYPE,
                assertion: assertion.read(),
                federation_rule_id: &self.rule,
                organization_id: &self.organization,
                service_account_id: self.service_account.as_ref(),
                workspace_id: self.workspace.as_ref(),
            })
            .send()
            .await
            .map_err(http)?;

        let status = response.status();
        let headers = response.headers().clone();
        // Never grown, which would leave a copy behind.
        let mut body = Zeroizing::new(Vec::with_capacity(MAX_ANSWER_LEN));
        let mut too_long = false;
        while let Some(chunk) = response.chunk().await.map_err(http)? {
            too_long = body.len().saturating_add(chunk.len()) > MAX_ANSWER_LEN;
            if too_long {
                break;
            }
            body.extend_from_slice(&chunk);
        }

        // No text of the endpoint's goes in an error or the log: it was just
        // sent a secret, and answers with another. But for these two, if they
        // look like what they are.
        let request_id = |id: &str| {
            let id = client::as_request_id(id)?;
            (!shares(id, assertion.read().as_bytes(), 8)).then(|| id.to_owned())
        };
        let header_id = headers
            .get("request-id")
            .and_then(|id| request_id(id.to_str().ok()?));

        let retry_after = client::parse_retry_after(&headers)
            .map(|secs| Duration::from_secs(secs.into()));

        if status.is_redirection() {
            return Err(Error::Redirected {
                status: status.as_u16(),
            });
        }
        if too_long {
            return Err(Error::UnexpectedAnswer {
                status: status.as_u16(),
                reason: "longer than 64 KiB",
                request_id: header_id,
                retry_after,
            });
        }
        if status != StatusCode::OK {
            let said = std::str::from_utf8(&body)
                .ok()
                .and_then(|body| client::body_error(body).ok());
            let Some(said) = said else {
                return Err(Error::UnexpectedAnswer {
                    status: status.as_u16(),
                    reason: "not an error of the API's",
                    request_id: header_id,
                    retry_after,
                });
            };
            return Err(Error::Exchange {
                status: status.as_u16(),
                kind: Refusal::from(&said),
                request_id: header_id
                    .or_else(|| request_id(said.request_id()?)),
                should_retry: client::parse_should_retry(&headers),
                retry_after,
            });
        }

        let unexpected = |reason| Error::UnexpectedAnswer {
            status: status.as_u16(),
            reason,
            // The access token is in there, or something of it.
            request_id: header_id.clone().filter(|id| !shares(id, &body, 8)),
            retry_after,
        };
        // Serde's error quotes the value it did not expect.
        let Granted {
            access_token,
            token_type,
            expires_in,
            scope,
        } = serde_json::from_slice(&body)
            .map_err(|_| unexpected("not a token's fields"))?;
        if !token_type.eq_ignore_ascii_case("bearer") {
            return Err(unexpected("not a bearer token"));
        }
        if access_token.read().len() > MAX_ACCESS_TOKEN_LEN {
            return Err(unexpected("a token longer than 8 KiB"));
        }
        if expires_in == 0 {
            return Err(unexpected("a token that has already run out"));
        }
        let lifetime = Duration::from_secs(expires_in).min(MAX_LIFETIME);
        let key = Key::bearer(access_token.read().to_owned())
            .map_err(|_| unexpected("not a well-formed token"))?;
        let scope =
            scope.filter(|all| all.split(' ').all(|one| SCOPES.contains(&one)));

        #[cfg(feature = "log")]
        log::debug!(
            "Got an access token for {expires_in} s, scope {}",
            scope
                .as_deref()
                .unwrap_or("left out (none, or not a known one)")
        );

        Ok(AccessToken {
            key,
            lifetime,
            scope,
        })
    }
}

/// `task`, unless it takes longer than `limit`: then it is dropped.
///
/// The timer is a thread, as this crate depends on no runtime to have one. It
/// ends with the task. A `task` that blocks can't be dropped.
async fn within<T, F>(limit: Duration, task: F) -> Result<T, Error>
where
    F: Future<Output = Result<T, Error>>,
{
    let (_task_runs, task_ends) = mpsc::channel::<()>();
    let (ring, alarm) = oneshot::channel();
    in_thread(move || {
        if let Err(RecvTimeoutError::Timeout) = task_ends.recv_timeout(limit) {
            // No one listens if the task ended just now.
            let _ = ring.send(());
        }
    })?;
    match select(pin!(task), alarm).await {
        Either::Left((result, _)) => result,
        Either::Right(_) => Err(Error::TimedOut),
    }
}

fn in_thread(work: impl FnOnce() + Send + 'static) -> Result<(), Error> {
    std::thread::Builder::new()
        .name("misanthropic".into())
        .spawn(work)
        .map(drop)
        .map_err(|error| Error::Source(error.into()))
}

/// The client for exchanges. It follows no redirect, even within the host:
/// none is documented, and one would take the identity token along.
fn http(builder: reqwest::ClientBuilder) -> reqwest::Client {
    client::build(builder.redirect(reqwest::redirect::Policy::none()))
}

#[async_trait::async_trait]
impl Source for Federation {
    async fn token(&self) -> Result<AccessToken, BoxError> {
        Ok(self.exchange().await?)
    }
}

impl std::fmt::Debug for Federation {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let account = self.service_account.as_ref();
        let workspace = self.workspace.as_ref();
        f.debug_struct("Federation")
            .field("rule", &shown(self.rule.as_str()))
            .field("organization", &shown(self.organization.as_str()))
            .field("identity", &self.identity)
            .field("service_account", &account.map(|id| shown(id.as_str())))
            .field("workspace", &workspace.map(|id| shown(id.as_str())))
            .field("url", &self.url.as_str())
            .finish_non_exhaustive()
    }
}

/// `id`, unless it is a token that was pasted in the wrong place.
fn shown(id: &str) -> &str {
    if key::has_a_token(id) {
        "[REDACTED: looks like a token]"
    } else {
        id
    }
}

fn token_url() -> Url {
    client::constant(Federation::TOKEN_URL)
}

const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

/// The body of a [token exchange request].
///
/// [token exchange request]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#token-exchange-request>
#[derive(Serialize)]
struct Exchange<'a> {
    grant_type: &'static str,
    assertion: &'a str,
    federation_rule_id: &'a FederationRuleId,
    organization_id: &'a OrganizationId,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_account_id: Option<&'a ServiceAccountId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_id: Option<&'a WorkspaceId>,
}

/// The [answer] to an [`Exchange`].
///
/// [answer]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#token-exchange-response>
#[derive(Deserialize)]
struct Granted {
    access_token: Token,
    token_type: String,
    expires_in: u64,
    scope: Option<String>,
}

/// The documented [scopes]. A claim of the identity token can look like one.
///
/// [scopes]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#oauth-scopes>
const SCOPES: [&str; 5] = [
    "workspace:developer",
    "workspace:inference",
    "workspace:manage_tunnels",
    "org:admin",
    "flagged_messages:read",
];

/// Where the identity token, a JWT of your identity provider, comes from. It
/// is fetched for every exchange.
///
/// This crate's copies of it, and of the answer, are zeroized after that. The
/// request's body is not: it is in the HTTP client's hands, as are the headers
/// of a request with the access token.
#[derive(Clone)]
pub struct IdentityToken(Origin);

type Fetch =
    dyn Fn() -> BoxFuture<'static, Result<Token, BoxError>> + Send + Sync;

#[derive(Clone)]
enum Origin {
    File(Arc<TokenFile>),
    /// What was given as a path looked like a token.
    NotAPath,
    Fetch(Arc<Fetch>),
}

impl IdentityToken {
    /// The contents of this file, without the whitespace around them, read
    /// again for every exchange: something else must keep it fresh, as
    /// [Kubernetes] does a projected token.
    ///
    /// The path is not read until the first exchange, and must then lead to a
    /// regular file, through any number of symbolic links. Who can read the
    /// file is up to you.
    ///
    /// [Kubernetes]: <https://platform.claude.com/docs/en/manage-claude/wif-providers/kubernetes>
    ///
    /// This takes the path, not the token. One with what looks like a token
    /// anywhere in it (a JWT, whose first part is a JSON object) is wiped and
    /// never shown, and every exchange fails with an error that says so.
    pub fn file<P>(path: P) -> Self
    where
        P: Into<PathBuf>,
    {
        let path = path.into();
        if key::has_a_token(&path.to_string_lossy()) {
            // As bytes, whatever the platform: only to wipe them.
            let mut bytes = path.into_os_string().into_encoded_bytes();
            bytes.zeroize();
            return Self(Origin::NotAPath);
        }
        Self(Origin::File(TokenFile::new(path, read_blocking)))
    }

    /// The path of the [`file`](Self::file), if it is one.
    pub fn path(&self) -> Option<&Path> {
        match &self.0 {
            Origin::File(file) => Some(&file.path),
            Origin::NotAPath | Origin::Fetch(_) => None,
        }
    }

    /// The token this returns, for a provider you have to ask, like
    /// [GitHub Actions] or a cloud's metadata server. It must be a new one
    /// each time.
    ///
    /// ```rust
    /// # use std::io;
    /// # async fn ask_the_provider() -> io::Result<String> {
    /// #     Ok("header.claims.signature".into())
    /// # }
    /// use misanthropic::federation::IdentityToken;
    ///
    /// let identity = IdentityToken::from_fn(|| async {
    ///     let jwt: String = ask_the_provider().await?;
    ///     Ok::<_, io::Error>(jwt)
    /// });
    /// ```
    ///
    /// It has what is left of 30 seconds, after which its future is dropped
    /// and the request fails, unless the last token is still good. One that
    /// **blocks** can't be stopped, and holds up the runtime: don't.
    ///
    /// Its error is a [`credential::Error::Source`], and is shown and logged
    /// as it is: leave the token out of it.
    ///
    /// [GitHub Actions]: <https://platform.claude.com/docs/en/manage-claude/wif-providers/github-actions>
    /// [`credential::Error::Source`]: crate::credential::Error::Source
    pub fn from_fn<F, Fut, T, E>(fetch: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<T, E>> + Send + 'static,
        T: Into<Token>,
        E: Into<BoxError>,
    {
        Self(Origin::Fetch(Arc::new(move || {
            fetch()
                .map(|result| result.map(Into::into).map_err(Into::into))
                .boxed()
        })))
    }

    /// A new token, if it can be one.
    async fn fetch(&self) -> Result<Token, Error> {
        let token = match &self.0 {
            Origin::File(file) => file.read().await?,
            Origin::NotAPath => return Err(Error::TokenAsPath),
            Origin::Fetch(fetch) => fetch().await?,
        };
        if token.read().len() > MAX_IDENTITY_TOKEN_LEN {
            return Err(Error::IdentityTooLarge);
        }
        // The API would say so too, but only in the Console.
        if !key::is_token(token.read().as_bytes()) {
            return Err(Error::InvalidIdentity);
        }
        Ok(token)
    }
}

impl std::fmt::Debug for IdentityToken {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match &self.0 {
            Origin::File(file) => {
                f.debug_tuple("IdentityToken").field(&file.path).finish()
            }
            Origin::NotAPath => f.write_str(
                "IdentityToken([REDACTED: looks like a token, not a path])",
            ),
            Origin::Fetch(_) => f.write_str("IdentityToken(_)"),
        }
    }
}

/// A file, and who waits for what it holds.
///
/// It is read on a thread, so that a file system that hangs holds up neither
/// the runtime nor its timers, and that needs no `tokio` feature. There is one
/// thread at a time, however many ask or give up: with a file system that
/// hangs, they wait for that one, for as long as an exchange may take.
struct TokenFile {
    path: PathBuf,
    read: fn(&Path) -> Result<Token, Error>,
    waiting: Mutex<Waiting>,
}

#[derive(Default)]
struct Waiting {
    /// Each gets a read of its own, as a token can be good for one exchange.
    queue: VecDeque<oneshot::Sender<Result<Token, Error>>>,
    /// Whether a thread is there to serve them.
    served: bool,
}

impl TokenFile {
    fn new(
        path: PathBuf,
        read: fn(&Path) -> Result<Token, Error>,
    ) -> Arc<Self> {
        Arc::new(Self {
            path,
            read,
            waiting: Mutex::default(),
        })
    }

    async fn read(self: &Arc<Self>) -> Result<Token, Error> {
        let (tx, rx) = oneshot::channel();
        {
            let mut waiting = self.waiting();
            waiting.queue.retain(|tx| !tx.is_canceled());
            waiting.queue.push_back(tx);
            if !waiting.served {
                let file = self.clone();
                in_thread(move || file.serve())?;
                waiting.served = true;
            }
        }
        // It is answered unless the thread is killed.
        rx.await.unwrap_or(Err(Error::Panicked))
    }

    /// Read the file for one after the other, until no one waits.
    fn serve(&self) {
        while let Some(tx) = self.next() {
            let read = AssertUnwindSafe(|| (self.read)(&self.path));
            let token = catch_unwind(read).unwrap_or(Err(Error::Panicked));
            // Dropped, and wiped, if that one gave up: it may be old by now.
            let _ = tx.send(token);
        }
    }

    fn next(&self) -> Option<oneshot::Sender<Result<Token, Error>>> {
        let mut waiting = self.waiting();
        waiting.queue.retain(|tx| !tx.is_canceled());
        let next = waiting.queue.pop_front();
        waiting.served = next.is_some();
        next
    }

    /// Never held while the file is read.
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Read a token file, or just enough of it to tell that it is too large, as
/// is one with anything but whitespace beyond the limit.
fn read_blocking(path: &Path) -> Result<Token, Error> {
    let unreadable = |source| Error::IdentityFile {
        path: path.into(),
        source,
    };
    let regular = |metadata: fs::Metadata| match metadata.is_file() {
        true => Ok(()),
        false => Err(Error::NotAFile { path: path.into() }),
    };
    // Before it is opened, as opening a pipe waits for a writer, and again
    // after, as it could have been replaced.
    regular(fs::metadata(path).map_err(unreadable)?)?;
    let mut file = File::open(path).map_err(unreadable)?;
    regular(file.metadata().map_err(unreadable)?)?;

    // One more than allowed. Never grown, which would leave a copy behind.
    let limit = MAX_IDENTITY_TOKEN_LEN + 1;
    let mut bytes = Zeroizing::new(Vec::with_capacity(limit + 1));
    // Whitespace doesn't count, before the token or after it. Read byte by
    // byte, as there is seldom any, and a buffer would keep a copy.
    let next = |file: &mut File| {
        let mut byte = [0];
        loop {
            match file.read_exact(&mut byte) {
                Ok(()) if byte[0].is_ascii_whitespace() => {}
                Ok(()) => return Ok(Some(byte[0])),
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                    return Ok(None);
                }
                Err(e) => return Err(unreadable(e)),
            }
        }
    };
    bytes.extend(next(&mut file)?);
    file.by_ref()
        .take(limit.saturating_sub(bytes.len()) as u64)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() == limit && next(&mut file)?.is_some() {
        return Err(Error::IdentityTooLarge);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| match bytes.len() {
        // Cut in the middle of a character.
        len if len == limit => Error::IdentityTooLarge,
        _ => Error::InvalidIdentity,
    })?;
    Ok(Token::from(text.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use std::sync::atomic::{AtomicBool, Ordering};

    use futures::future::join_all;
    use wiremock::{MockServer, ResponseTemplate};

    use super::*;
    use crate::{
        Client, Credential, Prompt,
        client::AnthropicError,
        credential,
        tests::mock_federation::{
            ACCESS, MockFederation, denied, granted, malformed, out_of_scope,
            redirect,
        },
    };

    const MESSAGES: &str = "/v1/messages";

    /// For a test that needs an environment or a logger of its own: it runs
    /// itself again, alone in a process.
    mod alone {
        use std::process::Command;

        const CHILD: &str = "MISANTHROPIC_TEST_ALONE";

        pub(super) fn is_child() -> bool {
            std::env::var_os(CHILD).is_some()
        }

        /// What `test`, of this module, prints.
        pub(super) fn run(
            test: &str,
            set: impl FnOnce(&mut Command) -> &mut Command,
        ) -> String {
            let mut child = Command::new(std::env::current_exe().unwrap());
            let child = child
                .args(["--exact", "--nocapture"])
                .arg(format!("federation::tests::{test}"))
                .env(CHILD, "1");
            let output = set(child).output().unwrap();
            let [out, err] = [output.stdout, output.stderr]
                .map(|bytes| String::from_utf8(bytes).unwrap());
            assert!(output.status.success(), "{out}{err}");
            assert!(out.contains("1 passed"), "{out}");
            out + &err
        }
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    async fn say_hi(client: &Client) -> client::Result<()> {
        client.message(Prompt::user("Hi")).await.map(drop)
    }

    /// The credential error in `result`.
    #[track_caller]
    fn refused(result: client::Result<()>) -> Arc<Error> {
        match result.unwrap_err() {
            client::Error::Credential(error) => error,
            error => panic!("{error:?}"),
        }
    }

    #[track_caller]
    fn is_authentication(result: client::Result<()>) {
        let error = result.unwrap_err();
        assert!(
            matches!(
                error,
                client::Error::Anthropic(AnthropicError::Authentication { .. })
            ),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn the_exchange_is_as_documented() {
        let mock = MockFederation::start().await;
        let jwt = mock.identity_token();
        for federation in [
            mock.federation(),
            mock.federation()
                .workspace_id("wrkspc_1")
                .service_account_id("svac_1"),
        ] {
            mock.exchange(granted(ACCESS, 600)).await;
            let token = federation.exchange().await.unwrap();
            assert_eq!(token.key.read(), ACCESS.as_bytes());
            assert_eq!(token.lifetime, secs(600));
            assert_eq!(token.scope.unwrap(), "workspace:inference");
        }

        // Every field, and no other.
        let mut expected = vec![
            ("assertion", jwt.as_str()),
            ("federation_rule_id", "fdrl_mock"),
            ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
            ("organization_id", "00000000-0000-0000-0000-000000000000"),
        ];
        let bodies = mock.exchanges().await;
        let fields = |n: usize| -> Vec<(&str, &str)> {
            let mut fields: Vec<_> = bodies[n]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str().unwrap()))
                .collect();
            fields.sort();
            fields
        };
        assert_eq!(fields(0), expected);
        expected.push(("service_account_id", "svac_1"));
        expected.push(("workspace_id", "wrkspc_1"));
        assert_eq!(fields(1), expected);

        let request = &mock.sent(Federation::PATH).await[0];
        assert_eq!(request.headers["content-type"], "application/json");
        assert!(!request.headers.contains_key("authorization"));
    }

    /// One exchange for as long as the token is good, clones included, and
    /// then one with what the file holds by then.
    #[tokio::test]
    async fn a_token_is_reused_then_renewed_from_the_file() {
        let mock = MockFederation::start().await;
        let client = mock.client();
        let first = mock.identity_token();
        mock.exchange(granted("one", 3600)).await;
        mock.accept("one").await;
        say_hi(&client).await.unwrap();
        say_hi(&client.clone()).await.unwrap();
        assert_eq!(mock.exchanges().await.len(), 1);

        let second = mock.rotate();
        assert_ne!(first, second);
        mock.exchange(granted("two", 3600)).await;
        mock.accept("two").await;
        client.credential.advance(secs(3600 - 119));
        say_hi(&client).await.unwrap();

        let bodies = mock.exchanges().await;
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["assertion"], first);
        assert_eq!(bodies[1]["assertion"], second);
        assert_eq!(mock.tokens_sent().await, ["one", "one", "two"]);
    }

    /// No request a federated client can make has an `x-api-key`, and all have
    /// the token.
    #[tokio::test]
    async fn no_request_ever_has_an_api_key() {
        let mock = MockFederation::start().await;
        let client = mock.client();
        mock.exchange(granted(ACCESS, 3600)).await;
        // What comes back doesn't matter: nothing but 404s.
        let prompt = || Prompt::user("Hi");
        client.message(prompt()).await.unwrap_err();
        assert!(client.stream(prompt()).await.is_err());
        client.count_tokens(prompt()).await.unwrap_err();
        client.models().await.unwrap_err();
        client.model("m").await.unwrap_err();
        client.delete_file("f").await.unwrap_err();
        let upload = || crate::files::Upload::new("a.txt", "hello");
        client.upload_file(upload()).await.unwrap_err();
        client.delete_skill("s").await.unwrap_err();
        client.get_raw(client.models_url.as_str()).await.unwrap();
        client
            .post_raw(client.batch_url.as_str(), prompt())
            .await
            .unwrap();
        client
            .request_raw(reqwest::Method::GET, client.batch_url.as_str())
            .await
            .unwrap()
            .send()
            .await
            .unwrap();

        let requests = mock.requests().await;
        assert_eq!(requests.len(), 1 + 11);
        for request in requests {
            assert!(!request.headers.contains_key("x-api-key"));
            let token = request.headers.get("authorization");
            if request.url.path() == Federation::PATH {
                assert!(token.is_none());
            } else {
                assert_eq!(token.unwrap(), &format!("Bearer {ACCESS}"));
            }
        }
    }

    /// Whatever goes wrong with the exchange, the request is not sent, with
    /// any credential or none.
    #[tokio::test]
    async fn a_failed_exchange_sends_nothing_else() {
        let mock = MockFederation::start().await;
        let elsewhere = MockServer::start().await;
        for (answer, retryable) in [
            (denied(), false),
            (malformed(), false),
            (ResponseTemplate::new(529), true),
            (ResponseTemplate::new(200), false),
            (redirect(307, &elsewhere.uri()), false),
        ] {
            mock.exchange(answer).await;
            let error = refused(say_hi(&mock.client()).await);
            assert_eq!(error.is_retryable(), retryable, "{error}");
        }
        assert!(mock.sent(MESSAGES).await.is_empty());
        assert!(elsewhere.received_requests().await.unwrap().is_empty());
    }

    /// A refused identity token is refused again, and spent if it wasn't.
    #[tokio::test]
    async fn a_final_no_is_not_asked_for_again_at_once() {
        let mock = MockFederation::start().await;
        let client = mock.client();
        mock.exchange(denied()).await;
        let first = refused(say_hi(&client).await);
        for _ in 0..19 {
            let error = refused(say_hi(&client.clone()).await);
            assert!(Arc::ptr_eq(&first, &error));
        }
        assert_eq!(mock.exchanges().await.len(), 1);

        client.credential.advance(credential::RETRY_AFTER);
        mock.exchange(granted("one", 3600)).await;
        mock.accept("one").await;
        say_hi(&client).await.unwrap();
        assert_eq!(mock.exchanges().await.len(), 2);
    }

    /// Nor does a crowd ask a busy endpoint one by one, for as long as it says
    /// if that makes sense.
    #[tokio::test]
    async fn a_busy_endpoint_is_left_alone_for_a_while() {
        let busy = || ResponseTemplate::new(529);
        let json = r#"{"type": "error", "error": {"type": "overloaded_error",
            "message": "Overloaded"}}"#;
        for (answer, hold) in [
            (busy(), 2),
            (busy().set_body_string(json), 2),
            (busy().insert_header("retry-after", "30"), 30),
            (
                busy()
                    .insert_header("retry-after", "7")
                    .set_body_string(json),
                7,
            ),
            (busy().insert_header("retry-after", "0"), 1),
            (busy().insert_header("retry-after", "86400"), 60),
            (busy().insert_header("retry-after", "soon"), 2),
        ] {
            let mock = MockFederation::start().await;
            let client = mock.client();
            mock.exchange(answer).await;
            for _ in 0..20 {
                assert!(refused(say_hi(&client).await).is_retryable());
            }
            client
                .credential
                .advance(Duration::from_millis(hold * 1000 - 500));
            refused(say_hi(&client).await);
            assert_eq!(mock.exchanges().await.len(), 1);

            client.credential.advance(secs(1));
            mock.exchange(granted("one", 3600)).await;
            mock.accept("one").await;
            say_hi(&client).await.unwrap();
        }
    }

    /// An id that a server makes of the token it grants.
    #[tokio::test]
    async fn a_request_id_is_short_and_not_of_a_token() {
        let mock = MockFederation::start().await;
        let real = "req_011CZkZCu8hGbp5mYRQgUmz9";
        for (id, token, shown) in [
            (real, "t", true),
            (&format!("req_{}", "a".repeat(28)), "t", true),
            (&format!("req_{}", "a".repeat(29)), "t", false),
            ("req_oat01SECRETSECRET", "xSECRETSECRETx", false),
        ] {
            let answer = granted(token, 0).insert_header("request-id", id);
            mock.exchange(answer).await;
            let error = mock.federation().exchange().await.unwrap_err();
            assert_eq!(error.to_string().contains(id), shown, "{error}");
        }
    }

    #[tokio::test]
    async fn errors_say_what_to_do() {
        let mock = MockFederation::start().await;
        mock.exchange(denied()).await;
        let error = refused(say_hi(&mock.client()).await);
        assert_eq!(
            error.to_string(),
            "token exchange refused (status 401) (request req_mock): denied. \
             The reason is only in the Console's \
             authentication history: \
             https://platform.claude.com/keys/workload-identity?tab=history"
        );
        mock.exchange(malformed()).await;
        let error = refused(say_hi(&mock.client()).await);
        assert_eq!(
            error.to_string(),
            "token exchange refused (status 400) (request req_mock): malformed \
             request. Check that the federation rule's id (`fdrl_...`), the \
             organization's (a UUID) and, if it is set, the workspace's \
             (`wrkspc_...`) are whole"
        );
    }

    #[tokio::test]
    async fn a_crowd_at_expiry_makes_one_exchange() {
        let mock = MockFederation::start().await;
        let client = mock.client();
        mock.exchange(granted("one", 3600)).await;
        mock.accept("one").await;
        say_hi(&client).await.unwrap();

        client.credential.advance(secs(3600));
        let slow = granted("two", 3600).set_delay(Duration::from_millis(100));
        mock.exchange(slow).await;
        mock.accept("two").await;
        let crowd = vec![client; 20];
        let replies = join_all(crowd.iter().map(say_hi)).await;
        assert!(replies.iter().all(Result::is_ok));
        assert_eq!(mock.exchanges().await.len(), 2);
    }

    /// An endpoint too slow to answer is as good as one that says no: the old
    /// token is used while it can be, and then it is an error.
    #[tokio::test]
    async fn a_failed_renewal_matters_only_when_the_token_runs_out() {
        let slow = || granted("late", 3600).set_delay(secs(20));
        for (answer, retryable) in [
            (denied as fn() -> ResponseTemplate, false),
            (slow as fn() -> ResponseTemplate, true),
        ] {
            let mock = MockFederation::start().await;
            let mut federation = mock.federation();
            // Long enough for the one that works on a busy machine.
            federation.timeout = secs(1);
            let client = mock.client_of(federation);
            mock.exchange(granted("one", 3600)).await;
            mock.accept("one").await;
            say_hi(&client).await.unwrap();

            client.credential.advance(secs(3600 - 100));
            mock.exchange(answer()).await;
            say_hi(&client).await.unwrap();
            assert_eq!(mock.exchanges().await.len(), 2);

            client.credential.advance(secs(75));
            mock.exchange(answer()).await;
            let error = refused(say_hi(&client).await);
            assert_eq!(error.is_retryable(), retryable, "{error}");
            assert_eq!(mock.tokens_sent().await, ["one", "one"]);
        }
    }

    /// A 401 gets one new token and one more try, for a stream too, and never
    /// a third.
    #[tokio::test]
    async fn a_refused_token_is_replaced_once() {
        let mock = MockFederation::start().await;
        let client = mock.client();
        mock.exchange(granted("one", 3600)).await;
        client.credential.key().await.unwrap();

        // Revoked.
        client.credential.advance(secs(60));
        mock.exchange(granted("two", 3600)).await;
        mock.accept("two").await;
        mock.answer(MESSAGES, denied()).await;
        client.stream(Prompt::user("Hi")).await.unwrap();
        assert_eq!(mock.tokens_sent().await, ["one", "two"]);
        let messages = mock.sent(MESSAGES).await;
        assert_eq!(messages[0].body, messages[1].body);

        // Every token refused.
        mock.reset().await;
        mock.answer(MESSAGES, denied()).await;
        client.credential.advance(secs(60));
        mock.exchange(granted("three", 3600)).await;
        is_authentication(say_hi(&client).await);
        assert_eq!(mock.tokens_sent().await, ["two", "three"]);
        // A token just made is not to blame: no exchange, no other try.
        is_authentication(say_hi(&client).await);
        assert_eq!(mock.tokens_sent().await, ["two", "three", "three"]);
        assert_eq!(mock.exchanges().await.len(), 1);
    }

    /// Nor is the request sent as anyone else if there is no new token. The
    /// error says that there was one, and which request it was refused in.
    #[tokio::test]
    async fn a_refused_token_that_cannot_be_replaced_is_an_error() {
        let mock = MockFederation::start().await;
        let shown = |id: &'static str| (id, Some(id.to_owned()));
        for (id, expected) in [
            shown("req_first"),
            // What is no id, or has the token in it, is not passed on.
            ("sk-ant", None),
            ("req_one_and_only", None),
        ] {
            mock.reset().await;
            let client = mock.client();
            mock.exchange(granted("one_and_only", 3600)).await;
            client.credential.key().await.unwrap();
            client.credential.advance(secs(60));
            mock.answer(MESSAGES, denied().insert_header("request-id", id))
                .await;
            mock.exchange(denied()).await;
            let error = say_hi(&client).await.unwrap_err();
            let message = error.to_string();
            assert!(message.contains("the API refused"), "{message}");
            assert!(message.contains("exchange refused"), "{message}");
            assert_eq!(message.contains(id), expected.is_some(), "{message}");
            let client::Error::TokenRefused { request_id, error } = error
            else {
                panic!("{error:?}");
            };
            assert_eq!(request_id, expected);
            assert!(matches!(*error, Error::Exchange { status: 401, .. }));
            assert_eq!(mock.tokens_sent().await, ["one_and_only"]);
        }
    }

    /// If the new token works, only the log says that the old one did not.
    #[cfg(feature = "log")]
    #[tokio::test]
    async fn a_refusal_that_a_new_token_mends_is_logged() {
        if !alone::is_child() {
            let output = alone::run(
                "a_refusal_that_a_new_token_mends_is_logged",
                |it| it.env("RUST_LOG", "trace"),
            );
            for line in [
                "refused the access token (request req_mock)",
                "answered 200 OK to a new access token (after request \
                 req_mock)",
            ] {
                assert!(output.contains(line), "{output}");
            }
            assert!(!output.contains(ACCESS), "{output}");
            return;
        }
        env_logger::init();
        let mock = MockFederation::start().await;
        let client = mock.client();
        mock.exchange(granted(ACCESS, 3600)).await;
        client.credential.key().await.unwrap();
        client.credential.advance(secs(60));
        mock.exchange(granted("two", 3600)).await;
        mock.accept("two").await;
        mock.answer(MESSAGES, denied()).await;
        say_hi(&client).await.unwrap();
    }

    /// Neither a fixed credential nor any other status is tried again.
    #[tokio::test]
    async fn nothing_else_is_sent_twice() {
        let mock = MockFederation::start().await;
        mock.answer(MESSAGES, denied()).await;
        let fixed = Client::bearer(ACCESS.into())
            .unwrap()
            .base_url(mock.uri())
            .unwrap();
        is_authentication(say_hi(&fixed).await);
        assert_eq!(mock.tokens_sent().await, [ACCESS]);

        mock.reset().await;
        let client = mock.client();
        mock.exchange(granted("one", 3600)).await;
        client.credential.key().await.unwrap();
        client.credential.advance(secs(60));
        mock.answer(MESSAGES, out_of_scope()).await;
        let error = say_hi(&client).await.unwrap_err();
        assert!(matches!(
            error,
            client::Error::Anthropic(AnthropicError::Permission { .. })
        ));
        assert_eq!(mock.tokens_sent().await, ["one"]);
        assert_eq!(mock.exchanges().await.len(), 1);
    }

    /// What creates something that lasts, or costs, is sent once, whatever
    /// could have passed it on before the 401. The caller is told, and the
    /// next request has a new token.
    #[tokio::test]
    async fn what_creates_something_is_not_repeated() {
        async fn refused_once(mock: &MockFederation, at: &str) -> Client {
            mock.reset().await;
            let client = mock.client();
            mock.exchange(granted("one", 3600)).await;
            client.credential.key().await.unwrap();
            client.credential.advance(secs(60));
            mock.answer(at, denied()).await;
            client
        }
        async fn check(
            mock: &MockFederation,
            at: &str,
            client: &Client,
            result: client::Result<()>,
        ) {
            let error = result.unwrap_err();
            assert!(
                matches!(
                    &error,
                    client::Error::Anthropic(
                        AnthropicError::Authentication { info, .. }
                    ) if info.token_replaced
                ),
                "{error:?}"
            );
            let message = error.to_string();
            assert!(message.contains("was not sent again"), "{message}");
            assert_eq!(mock.sent(at).await.len(), 1, "{at}");

            mock.exchange(granted("two", 3600)).await;
            mock.accept("two").await;
            say_hi(client).await.unwrap();
            assert_eq!(mock.tokens_sent().await, ["two"]);
        }

        let mock = MockFederation::start().await;
        let skill = || {
            crate::skills::Files::from([("s/SKILL.md", "---\nname: s\n---")])
        };

        let at = "/v1/files";
        let client = refused_once(&mock, at).await;
        let upload = crate::files::Upload::new("a.txt", "hello");
        let result = client.upload_file(upload).await.map(drop);
        check(&mock, at, &client, result).await;

        let at = "/v1/skills";
        let client = refused_once(&mock, at).await;
        let result = client.create_skill(skill()).await.map(drop);
        check(&mock, at, &client, result).await;

        let at = "/v1/skills/s/versions";
        let client = refused_once(&mock, at).await;
        let result = client.create_skill_version("s", skill()).await;
        check(&mock, at, &client, result.map(drop)).await;

        let at = "/v1/anything";
        let client = refused_once(&mock, at).await;
        let url = format!("{}{at}", mock.uri());
        let result = client.post(url, Prompt::user("Hi")).await;
        check(&mock, at, &client, result.map(drop)).await;

        #[cfg(feature = "batch")]
        {
            let at = "/v1/messages/batches";
            let client = refused_once(&mock, at).await;
            let result = client.batch([Prompt::user("Hi")]).await.map(drop);
            check(&mock, at, &client, result).await;

            let client = refused_once(&mock, at).await;
            let id = crate::batch::Id::default();
            let result = client.tagged_batch([(id, Prompt::user("Hi"))]).await;
            check(&mock, at, &client, result.map(drop)).await;
        }
    }

    /// A pre-warm is a message like any other: it is sent once more.
    #[tokio::test]
    async fn a_prewarm_is_repeated() {
        let mock = MockFederation::start().await;
        let client = mock.client();
        mock.exchange(granted("one", 3600)).await;
        client.credential.key().await.unwrap();
        client.credential.advance(secs(60));
        mock.exchange(granted("two", 3600)).await;
        mock.accept("two").await;
        mock.answer(MESSAGES, denied()).await;
        let prompt = Prompt::user("Hi").system("Long.").cache();
        client.message(prompt.prewarm().unwrap()).await.unwrap();
        assert_eq!(mock.tokens_sent().await, ["one", "two"]);
        for request in mock.sent(MESSAGES).await {
            let sent: serde_json::Value =
                serde_json::from_slice(&request.body).unwrap();
            assert_eq!(sent["max_tokens"], 0);
        }
    }

    /// Nor is a message whose tools act on other systems. One that only could
    /// have had such, and has none, is.
    #[tokio::test]
    async fn a_message_with_mcp_servers_is_not_repeated() {
        use crate::tool::McpServer;

        let server = || McpServer::new("a", "https://mcp.example/");
        for (servers, sent) in [(vec![], 2), (vec![server()], 1)] {
            for streaming in [false, true] {
                let mock = MockFederation::start().await;
                let client = mock.client();
                mock.exchange(granted("one", 3600)).await;
                client.credential.key().await.unwrap();
                client.credential.advance(secs(60));
                mock.exchange(granted("two", 3600)).await;
                mock.answer(MESSAGES, denied()).await;
                let mut json =
                    serde_json::to_value(Prompt::user("Hi")).unwrap();
                json["mcp_servers"] = serde_json::to_value(&servers).unwrap();
                let error = if streaming {
                    client.stream(json).await.err().unwrap()
                } else {
                    client.message(json).await.unwrap_err()
                };
                let client::Error::Anthropic(error) = error else {
                    panic!("{error:?}");
                };
                assert_eq!(error.info().token_replaced, sent == 1);
                let told = error.to_string().contains("not sent again");
                assert_eq!(told, sent == 1, "{error}");
                assert_eq!(mock.tokens_sent().await.len(), sent);
            }
        }
    }

    /// The rest is, as twice is no worse than once.
    #[tokio::test]
    async fn what_creates_nothing_is_repeated() {
        let mock = MockFederation::start().await;
        let client = mock.client();
        let mut expected = vec![];
        mock.exchange(granted("first", 3600)).await;
        client.credential.key().await.unwrap();
        for (n, call) in
            ["count", "list", "delete", "cancel"].iter().enumerate()
        {
            client.credential.advance(secs(60));
            mock.exchange(granted(&format!("token{n}"), 3600)).await;
            for to in [
                "/v1/messages/count_tokens",
                "/v1/models",
                "/v1/files/f",
                "/v1/messages/batches/b/cancel",
            ] {
                mock.answer(to, denied()).await;
            }
            let (to, result) = match *call {
                "count" => (
                    "/v1/messages/count_tokens",
                    client.count_tokens(Prompt::user("Hi")).await.map(drop),
                ),
                "list" => ("/v1/models", client.models().await.map(drop)),
                "delete" => {
                    ("/v1/files/f", client.delete_file("f").await.map(drop))
                }
                #[cfg(feature = "batch")]
                "cancel" => (
                    "/v1/messages/batches/b/cancel",
                    client.batch_cancel("b").await.map(drop),
                ),
                _ => continue,
            };
            is_authentication(result);
            expected.push(to);
            assert_eq!(mock.sent(to).await.len(), 2, "{to}");
        }
        assert_eq!(mock.exchanges().await.len(), 1 + expected.len());
    }

    /// A 307 would take the body, and so the identity token, with it.
    #[tokio::test]
    async fn a_redirect_never_takes_the_identity_token_to_another_host() {
        let mock = MockFederation::start().await;
        let elsewhere = MockServer::start().await;
        let mut client = mock.client();
        // Whatever the client itself does.
        client.inner = client::build(client::builder());
        for status in [301, 302, 303, 307, 308] {
            client.credential.advance(credential::RETRY_AFTER);
            mock.exchange(redirect(status, &elsewhere.uri())).await;
            let error = refused(say_hi(&client).await);
            assert!(matches!(
                *error,
                Error::Redirected { status: s } if s == status
            ));
        }
        // Nor within the host.
        client.credential.advance(credential::RETRY_AFTER);
        mock.exchange(redirect(307, &mock.uri())).await;
        refused(say_hi(&client).await);
        assert_eq!(mock.exchanges().await.len(), 6);
        assert!(elsewhere.received_requests().await.unwrap().is_empty());
    }

    /// An endpoint that quotes the tokens in every way we could think of. None
    /// gets into an error, or out with a token that was granted.
    #[tokio::test]
    async fn no_error_quotes_a_token() {
        let mock = MockFederation::start().await;
        let jwt = mock.identity_token();
        let raw = |status, body: String| {
            ResponseTemplate::new(status).set_body_raw(body, "text/plain")
        };
        let api = |kind: &str, message: &str| {
            format!(
                r#"{{"type": "error", "request_id": "{message}",
                "error": {{"type": "{kind}", "message": "{message}",
                "details": {{"error_code": "{message}",
                "near": "{message}"}}}}}}"#
            )
        };
        let sub = "system:serviceaccount:mock:worker";
        let again = URL_SAFE_NO_PAD.encode(&jwt);
        let signature = jwt.rsplit('.').next().unwrap();
        let quotes = [
            jwt.clone(),
            // Escaped: `e` as `\\u0065`.
            jwt.replacen('e', "\\u0065", 1),
            // Cut short, at either end.
            jwt[..jwt.len() - 4].into(),
            jwt[4..].into(),
            format!("near {}", &signature[..10]),
            again.clone(),
            format!("no rule for {sub}"),
            ACCESS.into(),
            format!("{}\\n{}", &jwt[..20], &jwt[20..]),
        ];
        let mut answers = vec![];
        for quote in &quotes {
            for kind in ["invalid_request_error", "authentication_error"] {
                answers.push(raw(400, api(kind, quote)));
            }
            answers.push(raw(401, api("authentication_error", quote)));
            answers.push(raw(500, api("api_error", quote)));
            // As the kind, too.
            answers.push(raw(418, api(quote, "?")));
            answers.push(raw(502, format!("<html>{quote}</html>")));
            answers.push(raw(200, quote.clone()));
            answers.push(raw(201, quote.clone()));
            // Serde would quote the string.
            answers.push(raw(200, format!(r#"{{"expires_in": "{quote}"}}"#)));
        }
        // In the header, and in one that would pass for an id.
        for id in [jwt.clone(), format!("req_{signature}"), ACCESS.into()] {
            answers.extend([
                denied().insert_header("request-id", id.as_str()),
                raw(502, "<html>".into())
                    .insert_header("request-id", id.as_str()),
                raw(200, "{}".into()).insert_header("request-id", id.as_str()),
            ]);
        }
        answers.push(granted(&format!("{ACCESS} "), 60));
        // A host name is lower-cased.
        for part in jwt.split('.') {
            answers.push(redirect(307, &format!("https://{part}.example")));
        }

        for answer in answers {
            mock.exchange(answer).await;
            let error = mock.federation().exchange().await.unwrap_err();
            let error = client::Error::from(Arc::new(error));
            let json = serde_json::to_string(&error).unwrap();
            let all = format!("{error} {error:?} {error:#?} {json}");
            for secret in [jwt.as_str(), again.as_str(), ACCESS, sub] {
                assert!(!shares(&all, secret.as_bytes(), 8), "{all}");
            }
        }

        // Granted all the same, but for a scope that is none.
        for scope in [&jwt, sub, ACCESS, "workspace:other", ""] {
            mock.exchange(raw(
                200,
                format!(
                    r#"{{"access_token": "{ACCESS}", "expires_in": 60,
                    "token_type": "Bearer", "scope": "{scope}"}}"#
                ),
            ))
            .await;
            let token = mock.federation().exchange().await.unwrap();
            assert_eq!(token.scope, None, "{scope}");
        }
    }

    /// Neither forever nor not at all, and no more is read than makes sense.
    #[tokio::test]
    async fn an_absurd_answer_is_refused_or_cut() {
        let mock = MockFederation::start().await;
        let federation = mock.federation();
        for (secs, lifetime) in [
            (1, 1),
            (86_400, 86_400),
            (86_401, 86_400),
            (u64::MAX, 86_400),
        ] {
            mock.exchange(granted(ACCESS, secs)).await;
            let token = federation.exchange().await.unwrap();
            assert_eq!(token.lifetime.as_secs(), lifetime);
        }
        let longest = "t".repeat(MAX_ACCESS_TOKEN_LEN);
        mock.exchange(granted(&longest, 60)).await;
        federation.exchange().await.unwrap();

        let endless = "x".repeat(MAX_ANSWER_LEN);
        for (answer, expected) in [
            (granted(ACCESS, 0), "already run out"),
            (granted(&format!("{longest}t"), 60), "longer than 8 KiB"),
            (granted(&endless, 60), "longer than 64 KiB"),
            (
                ResponseTemplate::new(500).set_body_string(endless.repeat(9)),
                "longer than 64 KiB",
            ),
        ] {
            mock.exchange(answer).await;
            let error = federation.exchange().await.unwrap_err();
            assert!(matches!(error, Error::UnexpectedAnswer { .. }));
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    /// What can't be an identity token is refused before it is sent.
    #[tokio::test]
    async fn a_bad_identity_token_is_not_sent() {
        let mock = MockFederation::start().await;
        let longest = "j".repeat(MAX_IDENTITY_TOKEN_LEN);
        mock.exchange(granted(ACCESS, 600)).await;
        mock.exchange(granted(ACCESS, 600)).await;
        for (contents, error) in [
            (format!("{longest}\r\n"), None),
            (format!("{longest}j"), Some("longer than 16 KiB")),
            // Whitespace before it is no part of it, nor makes one that is
            // too long shorter.
            (format!("\n\n{longest}{}", " ".repeat(99)), None),
            (format!("  {longest}jjj"), Some("longer than 16 KiB")),
            (
                format!("j{}j", " ".repeat(MAX_IDENTITY_TOKEN_LEN)),
                Some("longer than 16 KiB"),
            ),
            (
                "é".repeat(MAX_IDENTITY_TOKEN_LEN),
                Some("longer than 16 KiB"),
            ),
            (" \n".into(), Some("is empty")),
            ("a.b.c\nd.e.f".into(), Some("or not made only of")),
        ] {
            mock.write(&contents);
            let result = mock.federation().exchange().await;
            match error {
                None => assert!(result.is_ok()),
                Some(error) => {
                    let message = result.unwrap_err().to_string();
                    assert!(message.contains(error), "{message}");
                }
            }
        }
        let mut missing = mock.federation();
        missing.identity = IdentityToken::file("/no/such/token");
        let error = missing.exchange().await.unwrap_err();
        assert!(matches!(error, Error::IdentityFile { .. }));
        assert!(error.to_string().contains("/no/such/token"), "{error}");
        // Both whole.
        for exchange in mock.exchanges().await {
            assert_eq!(exchange["assertion"], longest);
        }
        assert_eq!(mock.exchanges().await.len(), 2);
    }

    /// A pipe with no writer would block whoever opens it, and a runtime of
    /// one thread with it.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_identity_token_is_only_read_from_a_regular_file() {
        let mock = MockFederation::start().await;
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let link = dir.path().join("link-to-pipe");
        std::os::unix::fs::symlink(&pipe, &link).unwrap();
        let mut federation = mock.federation();
        for path in [&pipe, &link, dir.path(), Path::new("/dev/zero")] {
            federation.identity = IdentityToken::file(path);
            let result =
                tokio::time::timeout(secs(5), federation.exchange()).await;
            let error = result.expect("it does not block").unwrap_err();
            assert!(matches!(error, Error::NotAFile { .. }), "{error}");
        }
        assert!(mock.exchanges().await.is_empty());

        // As Kubernetes has it: a link to a link to a file.
        let [data, token] = ["..data", "token"].map(|to| dir.path().join(to));
        std::os::unix::fs::symlink(mock.path(), &data).unwrap();
        std::os::unix::fs::symlink(&data, &token).unwrap();
        federation.identity = IdentityToken::file(token);
        mock.exchange(granted(ACCESS, 600)).await;
        federation.exchange().await.unwrap();
    }

    /// However many give up on a file system that hangs, one thread is stuck
    /// in it. When it comes back, whoever still waits gets a new read.
    #[tokio::test]
    async fn a_file_system_that_hangs_holds_one_thread() {
        /// The reads that started, and whether they may end.
        static READS: Mutex<(usize, bool)> = Mutex::new((0, false));
        static CHANGED: std::sync::Condvar = std::sync::Condvar::new();

        fn hang(_: &Path) -> Result<Token, Error> {
            let mut reads = READS.lock().unwrap();
            reads.0 += 1;
            let read = reads.0;
            drop(CHANGED.wait_while(reads, |reads| !reads.1).unwrap());
            Ok(Token::from(format!("read.number.{read}")))
        }

        let mock = MockFederation::start().await;
        let mut federation = mock.federation();
        let file = TokenFile::new("/hangs".into(), hang);
        federation.identity = IdentityToken(Origin::File(file.clone()));
        let client = mock.client_of(federation.clone());
        // Until the thread is in it.
        let mut first = Box::pin(say_hi(&client));
        while READS.lock().unwrap().0 == 0 {
            let brief = Duration::from_millis(1);
            assert!(tokio::time::timeout(brief, &mut first).await.is_err());
        }
        drop(first);
        for n in 0..50 {
            // By one client, by others of the same, and by hand.
            let other = mock.client_of(federation.clone());
            let client = if n % 2 == 0 { &client } else { &other };
            let brief = Duration::from_millis(5);
            let result = tokio::time::timeout(brief, say_hi(client)).await;
            assert!(result.is_err(), "it hangs");
        }
        // Nor for its own time limit.
        federation.timeout = Duration::from_millis(5);
        let error = federation.exchange().await.unwrap_err();
        assert!(matches!(error, Error::TimedOut));
        assert_eq!(READS.lock().unwrap().0, 1);
        assert!(file.waiting().queue.len() <= 1);

        federation.timeout = secs(5);
        mock.exchange(granted(ACCESS, 600)).await;
        let (result, ()) =
            futures::future::join(federation.exchange(), async {
                READS.lock().unwrap().1 = true;
                CHANGED.notify_all();
            })
            .await;
        result.unwrap();
        // Not the one that was read for someone who gave up.
        let sent = mock.exchanges().await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["assertion"], "read.number.2");
    }

    /// The one limit is over both, and what is left behind goes away.
    #[tokio::test]
    async fn a_token_that_never_comes_is_not_waited_for() {
        struct Dropped(Arc<AtomicBool>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let mock = MockFederation::start().await;
        let mut federation = mock.federation();
        federation.timeout = Duration::from_millis(50);
        let dropped = Arc::new(AtomicBool::new(false));
        let guard = dropped.clone();
        federation.identity = IdentityToken::from_fn(move || {
            let guard = Dropped(guard.clone());
            async move {
                let _guard = guard;
                std::future::pending::<Result<String, BoxError>>().await
            }
        });
        let client = mock.client_of(federation);
        let result = tokio::time::timeout(secs(5), say_hi(&client)).await;
        let error = refused(result.expect("it has a limit"));
        assert!(matches!(*error, Error::TimedOut));
        assert!(error.is_retryable());
        assert!(dropped.load(Ordering::SeqCst));
        assert!(mock.requests().await.is_empty());
    }

    /// `localhost` is this machine by definition here, port and all.
    #[tokio::test]
    async fn localhost_is_reached_by_name() {
        let mock = MockFederation::start().await;
        let base = mock.uri().replace("127.0.0.1", "localhost");
        let federation = mock.federation().base_url(&base).unwrap();
        let client = mock.client_of(federation).base_url(&base).unwrap();
        mock.exchange(granted("one", 3600)).await;
        mock.accept("one").await;
        say_hi(&client).await.unwrap();
        for request in mock.requests().await {
            let host = request.headers["host"].to_str().unwrap();
            assert!(host.starts_with("localhost:"), "{host}");
        }
    }

    /// The two are easy to mix up, and an error or a `Debug` would show it.
    #[tokio::test]
    async fn a_token_given_as_a_path_is_never_shown() {
        let mock = MockFederation::start().await;
        let jwt = mock.identity_token();
        // Its header is one of `{"typ":…`, not `{"`: no `eyJ`.
        let other = format!("ICB7ICJhbGciOiAi.{}", &jwt[3..]);
        for given in [
            jwt.clone(),
            format!(" {jwt}\n"),
            format!("Bearer {jwt}"),
            format!("/run/secrets/{jwt}"),
            format!("\"{jwt}\""),
            format!("'{jwt}'"),
            format!("{{\"value\":\"{jwt}\"}}"),
            format!("file:{jwt}"),
            format!("token={jwt}"),
            format!("./{other}"),
            format!("/run/{other}"),
            jwt[..30].into(),
            ACCESS.into(),
        ] {
            let mut federation = mock.federation();
            federation.identity = IdentityToken::file(&given);
            assert_eq!(federation.identity.path(), None);
            let shown = format!("{federation:?} {federation:#?}");
            assert!(shown.contains("not a path"), "{shown}");
            let error = refused(say_hi(&mock.client_of(federation)).await);
            assert!(matches!(*error, Error::TokenAsPath));
            let shown = format!("{shown} {error} {error:?}");
            for secret in [&given, &jwt] {
                assert!(
                    !shares(&shown, secret.trim().as_bytes(), 8),
                    "{shown}"
                );
            }
        }
        assert!(mock.exchanges().await.is_empty());

        for path in [
            "/var/run/secrets/anthropic.com/token",
            "/var/run/secrets/kubernetes.io/serviceaccount/token",
            "token.jwt",
            "token.v2.jwt",
            "id.token.txt",
            "/run/a.b.jwt",
            "eyJ.jwt",
            "/etc/tokens/claude-batch-worker.production-us-east-1.jwt",
            "/run/my-long-service-name.my-long-namespace-name.token",
            "C:\\tokens\\a.b.jwt",
        ] {
            let path = Path::new(path);
            assert_eq!(IdentityToken::file(path).path(), Some(path));
        }
    }

    #[tokio::test]
    async fn a_function_can_fetch_the_identity_token() {
        let mock = MockFederation::start().await;
        let mut federation = mock.federation();
        federation.identity = IdentityToken::from_fn(|| async {
            Ok::<_, std::io::Error>(String::from("a.b.c"))
        });
        mock.exchange(granted(ACCESS, 600)).await;
        federation.exchange().await.unwrap();
        assert_eq!(mock.exchanges().await[0]["assertion"], "a.b.c");

        federation.identity = IdentityToken::from_fn(|| async {
            Err::<String, _>("the provider is down")
        });
        let error = federation.exchange().await.unwrap_err();
        assert!(matches!(error, Error::Source(_)));
        assert_eq!(error.to_string(), "the provider is down");
    }

    #[test]
    fn only_https_or_this_machine_is_sent_an_identity_token() {
        let federation = || {
            Federation::new("fdrl_1", "org", IdentityToken::file("/no/file"))
        };
        assert_eq!(federation().url.as_str(), Federation::TOKEN_URL);
        assert_eq!(federation().url.path(), Federation::PATH);
        for (base, url) in [
            (
                "https://gw.example/a/",
                "https://gw.example/a/v1/oauth/token",
            ),
            ("http://localhost:1", "http://localhost:1/v1/oauth/token"),
            ("http://127.0.0.1:1", "http://127.0.0.1:1/v1/oauth/token"),
            ("http://[::1]:1", "http://[::1]:1/v1/oauth/token"),
        ] {
            let federation = federation()
                .base_url("https://first.example/with/a/path")
                .and_then(|federation| federation.base_url(base))
                .unwrap();
            assert_eq!(federation.url.as_str(), url);
        }
        for base in [
            "http://api.anthropic.com",
            "http://localhost.evil.example",
            "http://127.0.0.1.evil.example",
            "http://10.0.0.1",
            "http://0.0.0.0",
            "ftp://localhost",
        ] {
            let error = federation().base_url(base).unwrap_err();
            assert!(matches!(error, Error::InsecureUrl { .. }), "{base}");
        }
        let error = federation().base_url("/v1").unwrap_err();
        assert!(matches!(error, Error::InvalidUrl(_)));
    }

    /// Whichever way the URL or the token got there. An API key may go.
    #[tokio::test]
    async fn no_token_goes_out_over_plain_http() {
        const LAN: &str = "http://api.example.com";
        let mock = MockFederation::start().await;
        let insecure = |result: client::Result<()>| {
            let error = result.unwrap_err();
            assert!(
                matches!(
                    &error,
                    client::Error::InsecureUrl { host }
                        if host == "api.example.com"
                ),
                "{error:?}"
            );
        };
        let bearer = || Key::bearer(ACCESS.into()).unwrap();
        for credential in [Credential::from(mock.federation()), bearer().into()]
        {
            let there = Client::from_credential(credential);
            let there = there.base_url(LAN).unwrap();
            insecure(say_hi(&there).await);
            insecure(there.models().await.map(drop));
            let upload = crate::files::Upload::new("a.txt", "hello");
            insecure(there.upload_file(upload).await.map(drop));
            let raw = there.request_raw(reqwest::Method::GET, LAN).await;
            insecure(raw.map(drop));

            let mut client = Client::from_credential(there.credential);
            let hi = || Prompt::user("Hi");
            insecure(client.request_custom(hi(), LAN).await.map(drop));
            client.messages_url = Arc::new(Url::parse(LAN).unwrap());
            insecure(say_hi(&client).await);
        }
        let mut swapped = Client::new("k".repeat(key::LEN)).unwrap();
        swapped = swapped.base_url(LAN).unwrap();
        let raw = swapped.request_raw(reqwest::Method::GET, LAN).await;
        assert!(raw.is_ok());
        swapped.credential = bearer().into();
        insecure(say_hi(&swapped).await);
        // Nor is a token fetched for nothing.
        assert!(mock.requests().await.is_empty());
    }

    /// With `http_proxy` set, which `reqwest` heeds even for this machine. In
    /// a process of its own: it is one's whole environment.
    #[tokio::test]
    async fn a_proxy_never_sees_what_goes_to_this_machine() {
        if !alone::is_child() {
            let proxy = MockServer::start().await;
            alone::run("a_proxy_never_sees_what_goes_to_this_machine", |it| {
                it.env("http_proxy", proxy.uri())
                    .env_remove("no_proxy")
                    .env_remove("NO_PROXY")
                    .env_remove("REQUEST_METHOD")
            });
            // Only the one that shows that it is in use.
            let seen = proxy.received_requests().await.unwrap();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].url.path(), "/control");
            return;
        }

        let mock = MockFederation::start().await;
        let control = format!("{}/control", mock.uri());
        let heeds_it = client::build(client::builder());
        heeds_it.get(control).send().await.unwrap();
        mock.exchange(granted("one", 3600)).await;
        mock.answer(MESSAGES, out_of_scope()).await;
        say_hi(&mock.client()).await.unwrap_err();
        let api_key = Client::new("k".repeat(key::LEN)).unwrap();
        let api_key = api_key.base_url(mock.uri()).unwrap();
        say_hi(&api_key).await.unwrap_err();
        assert_eq!(mock.requests().await.len(), 3);
    }

    /// `reqwest` would add an `Authorization` of its own, and the retry of a
    /// 401 would not have it.
    #[tokio::test]
    async fn no_url_has_a_login_beside_a_token() {
        let mock = MockFederation::start().await;
        let client = mock.client();
        for login in ["user:s3cret", "user", ":s3cret"] {
            let base = mock.uri().replace("://", &format!("://{login}@"));
            let error = mock.federation().base_url(&base).unwrap_err();
            assert!(matches!(error, Error::UrlLogin));
            assert!(!format!("{error} {error:?}").contains("s3cret"));

            let client = client.clone().base_url(&base).unwrap();
            let error = say_hi(&client).await.unwrap_err();
            assert!(matches!(error, client::Error::UrlLogin { .. }));
            assert!(!format!("{error} {error:?}").contains("s3cret"));
        }
        assert!(mock.requests().await.is_empty());

        // An API key has a header of its own.
        let base = mock.uri().replace("://", "://user:s3cret@");
        let api_key = Client::new("k".repeat(key::LEN)).unwrap();
        let api_key = api_key.base_url(&base).unwrap();
        say_hi(&api_key).await.unwrap_err();
        assert_eq!(mock.requests().await.len(), 1);
    }

    /// What goes over the wire the second time is what went the first, but for
    /// the token.
    #[tokio::test]
    async fn the_retry_is_the_same_to_the_byte() {
        use std::{io::Write, net::TcpListener};

        /// The bytes of one request, answered with this status.
        fn serve(listener: &TcpListener, status: &str) -> String {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(secs(5))).unwrap();
            let mut request = String::new();
            let mut byte = [0];
            while !request.ends_with("\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0].into());
            }
            let length = request
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap();
            let mut body = vec![0; length.parse().unwrap()];
            stream.read_exact(&mut body).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-length: 0\r\n\
                 connection: close\r\n\r\n"
            )
            .unwrap();
            request + std::str::from_utf8(&body).unwrap()
        }

        let mock = MockFederation::start().await;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = Client::from_credential(mock.federation())
            .base_url(format!("http://{address}"))
            .unwrap()
            .beta("some-beta")
            .workspace_id("wrkspc_1");
        mock.exchange(granted("token-1", 3600)).await;
        client.credential.key().await.unwrap();
        client.credential.advance(secs(60));
        mock.exchange(granted("token-2", 3600)).await;

        let requests = std::thread::spawn(move || {
            ["401 Unauthorized", "500 Oops"].map(|it| serve(&listener, it))
        });
        say_hi(&client).await.unwrap_err();
        let [first, second] = requests.join().unwrap();
        assert!(first.contains("authorization: Bearer token-1\r\n"));
        assert_eq!(first.replace("token-1", "token-2"), second);
    }

    /// Nor one given as an id, in `Debug` here and the log in `tests/log.rs`.
    #[tokio::test]
    async fn a_token_given_as_an_id_is_not_shown() {
        let jwt = MockFederation::start().await.identity_token();
        let file = || IdentityToken::file("/no/file");
        for federation in [
            Federation::new(jwt.clone(), "org", file()),
            Federation::new("fdrl_1", format!("'{jwt}'"), file()),
            Federation::new("fdrl_1", "org", file()).workspace_id(jwt.clone()),
            Federation::new("fdrl_1", "org", file()).service_account_id(ACCESS),
        ] {
            let debug = format!("{federation:?} {federation:#?}");
            assert!(debug.contains("looks like a token"), "{debug}");
            for secret in [&jwt, ACCESS] {
                assert!(!shares(&debug, secret.as_bytes(), 8), "{debug}");
            }
        }
    }

    #[test]
    fn debug_shows_the_setup() {
        let federation = Federation::new(
            "fdrl_1",
            "org",
            IdentityToken::from_fn(|| async {
                Ok::<_, BoxError>(String::from("a.b.c"))
            }),
        );
        let debug = format!("{federation:?}");
        for part in ["fdrl_1", "org", "IdentityToken(_)", "/v1/oauth/token"] {
            assert!(debug.contains(part), "{debug}");
        }
    }
}
