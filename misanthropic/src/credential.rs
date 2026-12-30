//! What a [`Client`] authenticates with: a [`Credential`], either a [`Key`]
//! that stays as it is, or a [`Source`] of access tokens that run out and are
//! renewed.
//!
//! [Workload Identity Federation](crate::federation) is a [`Source`]. Write
//! one for any other way you get tokens: it only has to fetch one.
//!
//! ```rust
//! use std::time::Duration;
//!
//! use misanthropic::{
//!     Client, Key,
//!     credential::{AccessToken, BoxError, Source},
//! };
//!
//! struct Vault;
//!
//! #[async_trait::async_trait]
//! impl Source for Vault {
//!     async fn token(&self) -> Result<AccessToken, BoxError> {
//!         # let fetched = String::from("sk-ant-oat01-not-a-real-token");
//!         // …ask the vault…
//!         let hour = Duration::from_secs(3600);
//!         Ok(AccessToken::new(Key::bearer(fetched)?, hour))
//!     }
//! }
//!
//! let client = Client::from_credential(Vault);
//! ```
//!
//! [`Client`]: crate::Client

use std::{
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use futures::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared},
};

use crate::{Key, client::AnthropicError};

/// How long before a token runs out it is renewed, as the [official SDKs] do.
/// If that fails, it is used on until [`MANDATORY_REFRESH`].
///
/// A token that lives for less than twice as long is renewed halfway instead.
///
/// [official SDKs]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation#token-lifetime-and-refresh>
pub const ADVISORY_REFRESH: Duration = Duration::from_secs(120);

/// How long before a token runs out it is no longer used, as the
/// [official SDKs] do: a failure to renew it is then an [`Error`].
///
/// A token that lives for less than twice as long is used for half its life.
///
/// [official SDKs]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation#token-lifetime-and-refresh>
pub const MANDATORY_REFRESH: Duration = Duration::from_secs(30);

/// How long until the next try after one that failed, or that every request
/// waiting for it gave up on, while the last token is still good. It is longer,
/// up to a minute, if a retryable error's `Retry-After` header says so.
///
/// With none left, every request until then gets the same error, if the
/// endpoint gave a final answer ([`Error::Exchange`] and the like, unless they
/// are [retryable](Error::is_retryable)): the identity token is most likely the
/// same, single-use one still. After an error that is retryable that is 2
/// seconds, or what its `Retry-After` header says, up to a minute. After any
/// other, as when the file of an identity token can't be read, the next request
/// tries again.
pub const RETRY_AFTER: Duration = Duration::from_secs(10);

/// [`RETRY_AFTER`] for an endpoint that is busy or can't be reached.
const BUSY: Duration = Duration::from_secs(2);

/// The longest that a `Retry-After` is heeded.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// The [least] a federated token lives. One that is refused sooner has not
/// run out, so another would be refused too.
///
/// [least]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation#token-lifetime-and-refresh>
const MIN_LIFETIME: Duration = Duration::from_secs(60);

/// An error of any type, so that `?` works on all of them in a [`Source`].
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Why there is no credential to send.
///
/// The token endpoint is sent a secret and answers with another, so **nothing
/// it says is in here**: every message is this crate's own. Of the answer there
/// is the status, which of the documented [kinds](Refusal) of error it is, and
/// a request id if it has the shape of one.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file of a [`federation::IdentityToken`] could not be read.
    ///
    /// [`federation::IdentityToken`]: crate::federation::IdentityToken
    #[error("could not read the identity token in {}: {source}", path.display())]
    #[allow(missing_docs)]
    IdentityFile {
        path: PathBuf,
        source: std::io::Error,
    },
    /// What [`IdentityToken::file`] was given has what looks like a token in
    /// it, where the path of a file that holds one belongs. It is wiped, and
    /// not shown.
    ///
    /// [`IdentityToken::file`]: crate::federation::IdentityToken::file
    #[error(
        "the path of the identity token's file has what looks like a token in \
         it: write the token to a file and give the path of that"
    )]
    TokenAsPath,
    /// The path of an identity token leads to a directory, a pipe or a device,
    /// not to a regular file.
    #[error("the identity token {} is not a regular file", path.display())]
    #[allow(missing_docs)]
    NotAFile { path: PathBuf },
    /// The identity token could not be had and exchanged in 30 seconds.
    #[error("the identity token was not had and exchanged in time")]
    TimedOut,
    /// The identity token is longer than the 16 KiB the API [takes]. It was
    /// not sent.
    ///
    /// [takes]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#jwt-verification>
    #[error("the identity token is longer than 16 KiB")]
    IdentityTooLarge,
    /// The identity token is empty, or has a character no JWT has. It was not
    /// sent.
    #[error(
        "the identity token is empty, or not made only of ASCII letters, \
         digits and `-._~+/=`"
    )]
    InvalidIdentity,
    /// Not a URL that [`Federation::base_url`] can use.
    ///
    /// [`Federation::base_url`]: crate::federation::Federation::base_url
    #[error("not a URL for the token exchange: {}", crate::client::describe(.0))]
    InvalidUrl(#[source] reqwest::Error),
    /// [`Federation::base_url`] was given this origin, which would be sent
    /// identity tokens in the clear.
    ///
    /// [`Federation::base_url`]: crate::federation::Federation::base_url
    #[error(
        "{origin} can't be sent an identity token: use https (http is only \
         for a loopback host)"
    )]
    #[allow(missing_docs)]
    InsecureUrl { origin: String },
    /// [`Federation::base_url`] was given a URL with a user name or a password.
    /// The [`Client`](crate::Client) can't send one beside a token either.
    ///
    /// [`Federation::base_url`]: crate::federation::Federation::base_url
    #[error("the URL for the token exchange has a user name or a password")]
    UrlLogin,
    /// The API refused to exchange the identity token.
    ///
    /// Every denial ([`Refusal::Authentication`]) looks the same: the reason
    /// is only in the Console's [authentication history]. A malformed request
    /// ([`Refusal::InvalidRequest`]) is not in that history: a [malformed id
    /// or a missing one][400] is all it can be.
    ///
    /// [authentication history]: <https://platform.claude.com/keys/workload-identity?tab=history>
    /// [400]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#token-exchange-errors>
    #[error(
        "token exchange refused (status {status}){}: {kind}",
        request(.request_id.as_deref())
    )]
    #[allow(missing_docs)]
    Exchange {
        status: u16,
        kind: Refusal,
        request_id: Option<String>,
        /// Whether to retry, from the `x-should-retry` header.
        should_retry: Option<bool>,
        /// When to, from the `retry-after` header.
        retry_after: Option<Duration>,
    },
    /// The answer to the exchange is neither a token nor an error of the
    /// API's: from a proxy, say.
    #[error(
        "unexpected answer to the token exchange (status {status}){}: {reason}",
        request(.request_id.as_deref())
    )]
    #[allow(missing_docs)]
    UnexpectedAnswer {
        status: u16,
        /// What is wrong with it.
        reason: &'static str,
        request_id: Option<String>,
        /// When to retry, from the `retry-after` header.
        retry_after: Option<Duration>,
    },
    /// The token endpoint answered with a redirect. None is followed, even
    /// within the host: it would take the identity token along.
    #[error(
        "the token endpoint redirects (status {status}), which is not \
         followed: it would be sent the identity token"
    )]
    #[allow(missing_docs)]
    Redirected { status: u16 },
    /// The token exchange did not get an answer.
    #[error("token exchange failed: {}", crate::client::describe(.0))]
    Http(#[source] reqwest::Error),
    /// The [`Source`], or an
    /// [`IdentityToken::from_fn`](crate::federation::IdentityToken::from_fn),
    /// panicked. What it said is left out, as it could hold a token, but the
    /// panic hook will have printed it.
    #[error("the source of the credential panicked")]
    Panicked,
    /// Any other error of a [`Source`], or of an
    /// [`IdentityToken::from_fn`](crate::federation::IdentityToken::from_fn),
    /// in its own words.
    #[error("{0}")]
    Source(#[source] BoxError),
}

/// `id`, for the end of a message.
pub(crate) fn request(id: Option<&str>) -> String {
    id.map(|id| format!(" (request {id})")).unwrap_or_default()
}

/// Which of the API's [errors] a refused exchange is, by its `type`. It
/// displays as what that means, in this crate's words.
///
/// [errors]: <https://platform.claude.com/docs/en/api/errors>
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Refusal {
    /// `invalid_request_error`
    InvalidRequest,
    /// `authentication_error`
    Authentication,
    /// `permission_error`
    Permission,
    /// `rate_limit_error`
    RateLimit,
    /// `api_error`
    Api,
    /// `overloaded_error`
    Overloaded,
    /// `timeout_error`
    Timeout,
    /// Any other, known to the API or not.
    Other,
}

impl From<&AnthropicError> for Refusal {
    fn from(error: &AnthropicError) -> Self {
        match error {
            AnthropicError::InvalidRequest { .. } => Self::InvalidRequest,
            AnthropicError::Authentication { .. } => Self::Authentication,
            AnthropicError::Permission { .. } => Self::Permission,
            AnthropicError::RateLimit { .. } => Self::RateLimit,
            AnthropicError::API { .. } => Self::Api,
            AnthropicError::Overloaded { .. } => Self::Overloaded,
            AnthropicError::Timeout { .. } => Self::Timeout,
            _ => Self::Other,
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidRequest => {
                "malformed request. Check that the federation rule's id \
                 (`fdrl_...`), the organization's (a UUID) and, if it is set, \
                 the workspace's (`wrkspc_...`) are whole"
            }
            Self::Authentication => {
                "denied. The reason is only in the Console's authentication \
                 history: \
                 https://platform.claude.com/keys/workload-identity?tab=history"
            }
            Self::Permission => "not permitted",
            Self::RateLimit => "rate limited",
            Self::Api => "an internal error of the API",
            Self::Overloaded => "the API is overloaded",
            Self::Timeout => "the API timed out",
            Self::Other => "an error of another kind",
        })
    }
}

impl Error {
    /// Whether trying again may work with nothing changed: the endpoint could
    /// not be reached, was overloaded or failed, or the API
    /// [says so](AnthropicError::should_retry).
    ///
    /// A [`Source`](Self::Source)'s own error is not, as this can't tell. An
    /// identity token with a `jti` can only be exchanged [once], so try again
    /// with a fresh one.
    ///
    /// [once]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#jwt-verification>
    pub fn is_retryable(&self) -> bool {
        let transient = crate::client::is_retryable_status;
        match self {
            Self::Exchange {
                status,
                should_retry,
                ..
            } => should_retry.unwrap_or(transient(*status)),
            Self::UnexpectedAnswer { status, .. } => transient(*status),
            Self::Http(error) => crate::client::is_retryable_failure(error),
            Self::TimedOut => true,
            _ => false,
        }
    }

    /// How long the endpoint asks to be left alone, in its `retry-after`
    /// header. A [`Credential`] does so by itself, up to a minute.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::Exchange { retry_after, .. }
            | Self::UnexpectedAnswer { retry_after, .. } => *retry_after,
            _ => None,
        }
    }
}

impl Error {
    /// How long not to ask the endpoint again: see [`RETRY_AFTER`]. `None` if
    /// it wasn't asked.
    fn hold(&self) -> Option<Duration> {
        if !matches!(
            self,
            Self::Exchange { .. }
                | Self::UnexpectedAnswer { .. }
                | Self::Redirected { .. }
                | Self::Http(_)
                | Self::TimedOut
        ) {
            return None;
        }
        Some(if self.is_retryable() {
            self.retry_after().map_or(BUSY, |said| {
                said.clamp(Duration::from_secs(1), MAX_RETRY_AFTER)
            })
        } else {
            RETRY_AFTER
        })
    }
}

/// The crate's own [`Error`] is itself again; any other is a
/// [`Source`](Error::Source).
impl From<BoxError> for Error {
    fn from(error: BoxError) -> Self {
        error.downcast().map_or_else(Self::Source, |error| *error)
    }
}

/// A token from a [`Source`], and how long it is good for.
#[derive(Debug)]
#[non_exhaustive]
pub struct AccessToken {
    /// The token, from [`Key::bearer`].
    pub key: Key,
    /// How long it lives, from before it was asked for.
    pub lifetime: Duration,
    /// The [scope] it was granted, if that is known: a `Federation` gives only
    /// a documented one, as it shows no other text of the endpoint's.
    ///
    /// [scope]: <https://platform.claude.com/docs/en/manage-claude/wif-reference#oauth-scopes>
    pub scope: Option<String>,
}

impl AccessToken {
    /// A token that lives this long, counted from before it was asked for.
    pub fn new(key: Key, lifetime: Duration) -> Self {
        Self {
            key,
            lifetime,
            scope: None,
        }
    }

    /// Set the [`scope`](Self::scope).
    pub fn scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }
}

/// Where access tokens come from. It only fetches one: the [`Credential`]
/// made of it keeps the token, shares it between requests, and asks for the
/// next in time.
#[async_trait::async_trait]
pub trait Source: Send + Sync {
    /// Fetch a new token. Never return the last one again.
    ///
    /// This is dropped halfway if every request that waits for it is, and has
    /// no other time limit than its own.
    ///
    /// **An error is logged and shown word for word**, and every request that
    /// waited gets it: leave tokens, and answers that may quote one, out of it.
    /// (That of a [`Federation`](crate::federation::Federation) has none.)
    async fn token(&self) -> Result<AccessToken, BoxError>;
}

/// What a [`Client`] authenticates with. Made from a [`Key`], which is sent
/// as it is, or from a [`Source`] such as a [`Federation`], whose tokens are
/// renewed before they run out.
///
/// Cheap to clone, and clones share one token: so do those of a [`Client`].
///
/// [`Client`]: crate::Client
/// [`Federation`]: crate::federation::Federation
#[derive(Clone)]
pub struct Credential(Kind);

#[derive(Clone)]
enum Kind {
    Fixed(Arc<Key>),
    Renewed(Arc<Renewed>),
}

impl Credential {
    /// The key or token to send now, fetched first if there is none that is
    /// still good. Call it at startup to find a mistake in the setup before
    /// the first request does.
    ///
    /// This is **the live secret**: whoever [reads](Key::read) it can use it
    /// until it runs out. Requests get it by themselves.
    ///
    /// However many ask at once, one token is fetched, and they share an
    /// error too, and so do those that ask soon after: see [`RETRY_AFTER`].
    pub async fn key(&self) -> Result<Arc<Key>, Arc<Error>> {
        match &self.0 {
            Kind::Fixed(key) => Ok(key.clone()),
            Kind::Renewed(renewed) => renewed.key().await,
        }
    }

    /// Whether it is, or can be, an access token: anything but an API key.
    pub(crate) fn is_token(&self) -> bool {
        match &self.0 {
            Kind::Fixed(key) => key.is_bearer(),
            Kind::Renewed(_) => true,
        }
    }

    /// Whether [`Self::key`] can change.
    pub(crate) fn is_renewed(&self) -> bool {
        matches!(self.0, Kind::Renewed(_))
    }

    /// Told that the API answered `key` with a 401, forget it. Whether another
    /// may fare better.
    pub(crate) fn reject(&self, key: &Arc<Key>) -> bool {
        match &self.0 {
            Kind::Fixed(_) => false,
            Kind::Renewed(renewed) => renewed.reject(key),
        }
    }

    /// Let this much time pass.
    #[cfg(test)]
    pub(crate) fn advance(&self, time: Duration) {
        if let Kind::Renewed(renewed) = &self.0 {
            *renewed.clock.skew.lock().unwrap() += time;
        }
    }

    /// Let this much time pass with the machine suspended.
    #[cfg(test)]
    fn sleep(&self, time: Duration) {
        if let Kind::Renewed(renewed) = &self.0 {
            *renewed.clock.asleep.lock().unwrap() += time;
        }
    }
}

impl From<Key> for Credential {
    fn from(key: Key) -> Self {
        Self(Kind::Fixed(Arc::new(key)))
    }
}

impl<S> From<S> for Credential
where
    S: Source + 'static,
{
    fn from(source: S) -> Self {
        Self(Kind::Renewed(Arc::new(Renewed {
            source: Box::new(source),
            state: Mutex::default(),
            clock: Clock::default(),
        })))
    }
}

impl std::fmt::Debug for Credential {
    /// Prints which kind it is, never a key or a token.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self.0 {
            Kind::Fixed(_) => "Credential(Key([REDACTED]))",
            Kind::Renewed(_) => "Credential(Source)",
        })
    }
}

/// A [`Source`] and its latest token.
struct Renewed {
    source: Box<dyn Source>,
    state: Mutex<State>,
    clock: Clock,
}

#[derive(Default)]
struct State {
    token: Option<Token>,
    /// The fetch in progress. Weak, so that it is dropped with the last
    /// request that waits for it, and never left half done.
    renewal: Option<WeakShared<Renewal>>,
    /// Why there is no newer token.
    failure: Option<Failure>,
    /// When the last renewal began, until it ends. One that every request
    /// gave up on never does.
    begun: Option<Moment>,
}

struct Failure {
    error: Arc<Error>,
    since: Moment,
}

type Renewal = BoxFuture<'static, Result<Arc<Key>, Arc<Error>>>;

struct Token {
    key: Arc<Key>,
    since: Moment,
    lifetime: Duration,
}

impl Token {
    /// Whether it runs out within `margin`, or half its life if that is less.
    fn runs_out(&self, margin: Duration, now: Moment) -> bool {
        let age = now.since(self.since);
        // This can never panic: it divides by a constant that isn't 0.
        age.saturating_add(margin.min(self.lifetime / 2)) >= self.lifetime
    }
}

/// A time by both clocks. The monotonic one stops on some systems (Linux and
/// macOS) while the machine is suspended, and the other can be set back.
#[derive(Clone, Copy)]
struct Moment {
    monotonic: Instant,
    wall: SystemTime,
}

impl Moment {
    /// The time since `earlier`, by the clock that says more: a token that is
    /// taken for too old is only renewed.
    fn since(self, earlier: Self) -> Duration {
        let wall = self.wall.duration_since(earlier.wall);
        self.monotonic
            .saturating_duration_since(earlier.monotonic)
            .max(wall.unwrap_or_default())
    }
}

/// The clocks, which tests can move.
#[derive(Default)]
struct Clock {
    #[cfg(test)]
    skew: Mutex<Duration>,
    /// Only by the wall clock.
    #[cfg(test)]
    asleep: Mutex<Duration>,
}

impl Clock {
    fn now(&self) -> Moment {
        let now = Moment {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        };
        #[cfg(test)]
        let now = {
            let skew = *self.skew.lock().unwrap();
            Moment {
                monotonic: now.monotonic + skew,
                wall: now.wall + skew + *self.asleep.lock().unwrap(),
            }
        };
        now
    }
}

impl Renewed {
    /// Never held across an await.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn key(self: &Arc<Self>) -> Result<Arc<Key>, Arc<Error>> {
        let (renewal, spare) = match self.plan() {
            Plan::Use(key) => return Ok(key),
            Plan::Fail(error) => return Err(error),
            Plan::Renew { renewal, spare } => (renewal, spare),
        };
        match (renewal.await, spare) {
            // If it is still good: failing can take a while.
            (Err(error), true) => match self.plan() {
                Plan::Use(key) => Ok(key),
                Plan::Fail(_) | Plan::Renew { .. } => Err(error),
            },
            (result, _) => result,
        }
    }

    /// What to do for one request.
    fn plan(self: &Arc<Self>) -> Plan {
        let mut state = self.state();
        let now = self.clock.now();
        let running = state.renewal.as_ref().and_then(WeakShared::upgrade);

        let failure = |hold: Duration| {
            let failure = state.failure.as_ref()?;
            (now.since(failure.since) < hold).then_some(failure)
        };
        let held = state.failure.as_ref().and_then(|f| f.error.hold());
        // As good as a failure, or while the endpoint hangs every request
        // would wait for it in turn, until its caller's own time limit.
        let abandoned = state
            .begun
            .is_some_and(|begun| now.since(begun) < RETRY_AFTER);

        let spare = match &state.token {
            Some(token) if !token.runs_out(MANDATORY_REFRESH, now) => {
                // One request renews it, the others go on with it.
                if !token.runs_out(ADVISORY_REFRESH, now)
                    || running.is_some()
                    || abandoned
                    || failure(held.unwrap_or_default().max(RETRY_AFTER))
                        .is_some()
                {
                    return Plan::Use(token.key.clone());
                }
                true
            }
            _ => false,
        };
        if let (None, false, Some(failure)) =
            (&running, spare, held.and_then(failure))
        {
            return Plan::Fail(failure.error.clone());
        }
        let renewal = running.unwrap_or_else(|| {
            let renewal = self.clone().renew().boxed().shared();
            state.renewal = renewal.downgrade();
            state.begun = Some(now);
            renewal
        });
        Plan::Renew { renewal, spare }
    }

    /// Fetch a token and keep it.
    async fn renew(self: Arc<Self>) -> Result<Arc<Key>, Arc<Error>> {
        let since = self.clock.now();
        // `Shared` never wakes the others that wait for one that panics. The
        // source's error can panic too, when it is shown. That is done here,
        // not under the lock, which a slow logger would hold up everyone with.
        let result = AssertUnwindSafe(async {
            let result = self.source.token().await.map_err(Error::from);
            #[cfg(feature = "log")]
            if let Err(error) = &result {
                log::warn!("Could not renew the access token: {error}");
            }
            result
        })
        .catch_unwind()
        .await
        .unwrap_or_else(|_| {
            #[cfg(feature = "log")]
            log::warn!("Could not renew the access token: it panicked");
            Err(Error::Panicked)
        });

        let mut state = self.state();
        state.renewal = None;
        state.begun = None;
        match result {
            Ok(AccessToken { key, lifetime, .. }) => {
                let key = Arc::new(key);
                state.failure = None;
                state.token = Some(Token {
                    key: key.clone(),
                    since,
                    lifetime,
                });
                Ok(key)
            }
            Err(error) => {
                let error = Arc::new(error);
                state.failure = Some(Failure {
                    error: error.clone(),
                    since: self.clock.now(),
                });
                Err(error)
            }
        }
    }

    fn reject(&self, key: &Arc<Key>) -> bool {
        let mut state = self.state();
        match &state.token {
            Some(token) if Arc::ptr_eq(&token.key, key) => {
                let age = self.clock.now().since(token.since);
                let ran_out = age >= MIN_LIFETIME;
                if ran_out {
                    state.token = None;
                }
                ran_out
            }
            // Another request got here first.
            _ => true,
        }
    }
}

enum Plan {
    Use(Arc<Key>),
    Fail(Arc<Error>),
    Renew {
        renewal: Shared<Renewal>,
        /// Whether there is a token to use if it fails.
        spare: bool,
    },
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use futures::{
        channel::oneshot,
        future::{join, join_all, poll_immediate},
    };

    use super::*;

    type Reply = Result<AccessToken, BoxError>;

    /// Hands out what is sent to it, when it is sent.
    #[derive(Clone, Default)]
    struct Script {
        replies: Arc<Mutex<VecDeque<oneshot::Receiver<Reply>>>>,
        asked: Arc<AtomicUsize>,
    }

    impl Script {
        /// The next reply, for a test to give later.
        fn later(&self) -> oneshot::Sender<Reply> {
            let (tx, rx) = oneshot::channel();
            self.replies.lock().unwrap().push_back(rx);
            tx
        }

        fn token(&self, name: &str, secs: u64) {
            self.later().send(token(name, secs)).unwrap();
        }

        fn failure(&self) {
            self.later().send(Err("no luck".into())).unwrap();
        }

        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    fn token(name: &str, secs: u64) -> Reply {
        let key = Key::bearer(name.into())?;
        Ok(AccessToken::new(key, Duration::from_secs(secs)))
    }

    #[async_trait::async_trait]
    impl Source for Script {
        async fn token(&self) -> Result<AccessToken, BoxError> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let reply = self.replies.lock().unwrap().pop_front();
            reply.expect("not asked for more than scripted").await?
        }
    }

    fn setup() -> (Script, Credential) {
        let script = Script::default();
        (script.clone(), script.into())
    }

    async fn read(credential: &Credential) -> String {
        let key = credential.key().await.unwrap();
        String::from_utf8(key.read().to_vec()).unwrap()
    }

    const fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[tokio::test]
    async fn a_token_is_kept_until_the_advisory_margin() {
        let (script, credential) = setup();
        script.token("one", 3600);
        script.token("two", 3600);
        assert_eq!(read(&credential).await, "one");
        credential.advance(secs(3600 - 120 - 5));
        assert_eq!(read(&credential.clone()).await, "one");
        assert_eq!(script.asked(), 1);
        credential.advance(secs(5));
        assert_eq!(read(&credential).await, "two");
        assert_eq!(read(&credential).await, "two");
        assert_eq!(script.asked(), 2);
    }

    /// Between the margins a failure costs nothing but the try, which is not
    /// repeated at once; past the second it is an error.
    #[tokio::test]
    async fn a_failure_is_an_error_only_past_the_mandatory_margin() {
        let (script, credential) = setup();
        script.token("one", 3600);
        read(&credential).await;
        credential.advance(secs(3600 - 115));
        script.failure();
        assert_eq!(read(&credential).await, "one");
        assert_eq!(read(&credential).await, "one");
        assert_eq!(script.asked(), 2);
        credential.advance(RETRY_AFTER);
        script.failure();
        assert_eq!(read(&credential).await, "one");
        assert_eq!(script.asked(), 3);

        credential.advance(secs(115 - 30));
        script.failure();
        let error = credential.key().await.unwrap_err();
        assert_eq!(error.to_string(), "no luck");
        script.token("two", 3600);
        assert_eq!(read(&credential).await, "two");
    }

    /// A renewal can take so long to fail that the old token is too old.
    #[tokio::test]
    async fn a_slow_failure_does_not_bring_back_a_token_that_ran_out() {
        let (script, credential) = setup();
        script.token("one", 3600);
        read(&credential).await;
        credential.advance(secs(3600 - 100));
        let first = script.later();
        let (result, ()) = join(credential.key(), async {
            credential.advance(secs(80));
            first.send(Err("slow".into())).unwrap();
        })
        .await;
        assert_eq!(result.unwrap_err().to_string(), "slow");
    }

    #[tokio::test]
    async fn a_crowd_makes_one_exchange_and_shares_its_error() {
        let (script, credential) = setup();
        for (reply, asked) in [(token("one", 3600), 1), (Err("no".into()), 2)] {
            let ok = reply.is_ok();
            let later = script.later();
            let clones = vec![credential.clone(); 50];
            let crowd = join_all(clones.iter().map(Credential::key));
            let (results, ()) = join(crowd, async {
                later.send(reply).unwrap();
            })
            .await;
            assert_eq!(script.asked(), asked);
            assert!(results.iter().all(|result| result.is_ok() == ok));
            credential.advance(secs(3600));
        }
    }

    /// The panic is one failure like any other: all four that wait hear of it,
    /// without what it said, and the next request starts afresh.
    #[tokio::test]
    async fn a_panic_hangs_no_one() {
        /// Panics the first time, once told to.
        struct Panics(Mutex<Option<oneshot::Receiver<()>>>);

        #[async_trait::async_trait]
        impl Source for Panics {
            async fn token(&self) -> Result<AccessToken, BoxError> {
                let first = self.0.lock().unwrap().take();
                if let Some(told) = first {
                    told.await?;
                    panic!("with s3cret");
                }
                token("one", 3600)
            }
        }

        let (tell, told) = oneshot::channel();
        let credential = Credential::from(Panics(Mutex::new(Some(told))));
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
        let all = tokio::time::timeout(secs(5), join_all(tasks)).await;
        for result in all.expect("no one is left waiting") {
            let error = result.unwrap().unwrap_err();
            assert!(matches!(*error, Error::Panicked));
            assert!(!format!("{error} {error:?}").contains("s3cret"));
        }
        assert_eq!(read(&credential).await, "one");
    }

    /// While one request renews a token that is still good, no other waits.
    #[tokio::test]
    async fn only_one_request_waits_in_the_advisory_window() {
        let (script, credential) = setup();
        script.token("one", 3600);
        read(&credential).await;
        credential.advance(secs(3600 - 100));
        let later = script.later();
        let mut first = Box::pin(credential.key());
        assert!(poll_immediate(&mut first).await.is_none());
        assert_eq!(read(&credential).await, "one");
        later.send(token("two", 3600)).unwrap();
        assert_eq!(first.await.unwrap().read(), b"two");
        assert_eq!(script.asked(), 2);
    }

    /// The request that started a renewal can go away: another that waits
    /// carries it on, and with none left the next one starts afresh.
    #[tokio::test]
    async fn a_cancelled_request_takes_no_other_with_it() {
        let (script, credential) = setup();
        let later = script.later();
        let mut first = Box::pin(credential.key());
        let mut second = Box::pin(credential.key());
        assert!(poll_immediate(&mut first).await.is_none());
        assert!(poll_immediate(&mut second).await.is_none());
        drop(first);
        later.send(token("one", 3600)).unwrap();
        assert_eq!(second.await.unwrap().read(), b"one");

        credential.advance(secs(3600));
        let abandoned = script.later();
        let mut third = Box::pin(credential.key());
        assert!(poll_immediate(&mut third).await.is_none());
        drop(third);
        assert!(abandoned.is_canceled());
        script.token("two", 3600);
        assert_eq!(read(&credential).await, "two");
    }

    /// While the endpoint hangs, whoever waits for it can give up. That is a
    /// failure too: the next ones go on with the old token for a while.
    #[tokio::test]
    async fn a_renewal_given_up_is_not_started_again_at_once() {
        let (script, credential) = setup();
        script.token("one", 3600);
        read(&credential).await;
        credential.advance(secs(3600 - 110));
        let abandoned = script.later();
        let mut first = Box::pin(credential.key());
        assert!(poll_immediate(&mut first).await.is_none());
        drop(first);
        assert!(abandoned.is_canceled());
        for _ in 0..3 {
            assert_eq!(read(&credential).await, "one");
        }
        assert_eq!(script.asked(), 2);

        credential.advance(RETRY_AFTER);
        script.token("two", 3600);
        assert_eq!(read(&credential).await, "two");
        // That one is over: the next is not held up by it.
        credential.advance(secs(3600 - 110));
        script.token("three", 3600);
        assert_eq!(read(&credential).await, "three");
    }

    /// Margins longer than a token's life would renew it at every request.
    #[tokio::test]
    async fn a_short_token_is_used_for_half_its_life() {
        let (script, credential) = setup();
        for (name, lifetime) in [("one", 60), ("two", 20)] {
            script.token(name, lifetime);
            assert_eq!(read(&credential).await, name);
            credential.advance(secs(lifetime / 2 - 1));
            assert_eq!(read(&credential).await, name);
            credential.advance(secs(2));
        }
        // One that never lived is for the request that fetched it.
        script.token("three", 0);
        script.token("four", u64::MAX);
        assert_eq!(read(&credential).await, "three");
        assert_eq!(read(&credential).await, "four");
        credential.advance(secs(1 << 30));
        assert_eq!(read(&credential).await, "four");
    }

    #[tokio::test]
    async fn a_token_is_rejected_once_and_only_when_it_can_have_run_out() {
        let (script, credential) = setup();
        script.token("one", 3600);
        let one = credential.key().await.unwrap();
        assert!(!credential.reject(&one));
        assert_eq!(read(&credential).await, "one");

        credential.advance(MIN_LIFETIME);
        script.token("two", 3600);
        assert!(credential.reject(&one));
        assert!(credential.reject(&one));
        assert_eq!(read(&credential).await, "two");
        // A late answer to the old one leaves the new one alone.
        assert!(credential.reject(&one));
        assert_eq!(read(&credential).await, "two");
        assert_eq!(script.asked(), 2);

        let fixed = Credential::from(Key::bearer("fixed".into()).unwrap());
        assert!(!fixed.reject(&fixed.key().await.unwrap()));
    }

    /// The monotonic clock stops while the machine sleeps; tokens age.
    #[tokio::test]
    async fn a_token_runs_out_while_the_machine_sleeps() {
        let (script, credential) = setup();
        script.token("one", 3600);
        let one = credential.key().await.unwrap();
        credential.sleep(secs(1800));
        assert_eq!(read(&credential).await, "one");
        script.token("two", 3600);
        assert!(credential.reject(&one));
        let two = credential.key().await.unwrap();
        assert_eq!(two.read(), b"two");
        assert!(!credential.reject(&two));

        credential.sleep(secs(3600));
        script.token("three", 3600);
        assert_eq!(read(&credential).await, "three");
    }

    #[test]
    fn debug_is_redacted() {
        let key = Key::bearer("s3cret".into()).unwrap();
        let token = AccessToken::new(key, secs(1));
        assert!(!format!("{token:?}").contains("s3cret"));
        let fixed = Credential::from(token.key);
        assert_eq!(format!("{fixed:?}"), "Credential(Key([REDACTED]))");
        assert_eq!(format!("{:?}", setup().1), "Credential(Source)");
    }

    #[test]
    fn what_is_worth_retrying() {
        let told = |status, should_retry| Error::Exchange {
            status,
            kind: Refusal::Other,
            request_id: None,
            should_retry,
            retry_after: None,
        };
        let exchange = |status| told(status, None);
        let answer = |status| Error::UnexpectedAnswer {
            status,
            reason: "?",
            request_id: None,
            retry_after: None,
        };
        for (error, retryable) in [
            (exchange(529), true),
            (exchange(429), true),
            (exchange(401), false),
            (exchange(400), false),
            (told(500, Some(false)), false),
            (told(400, Some(true)), true),
            (Error::Redirected { status: 307 }, false),
            (answer(502), true),
            (answer(200), false),
            (Error::InvalidIdentity, false),
            (Error::from(BoxError::from("?")), false),
        ] {
            assert_eq!(error.is_retryable(), retryable, "{error}");
        }
    }

    /// `?` in a [`Source`] boxes the crate's errors, and none is lost by it.
    #[test]
    fn a_boxed_error_is_itself_again() {
        let boxed = BoxError::from(Error::IdentityTooLarge);
        assert!(matches!(Error::from(boxed), Error::IdentityTooLarge));
    }

    /// By the `type` the API sends, each in words of its own.
    #[test]
    fn a_refusal_is_told_by_its_type() {
        let kinds = [
            ("invalid_request_error", Refusal::InvalidRequest),
            ("authentication_error", Refusal::Authentication),
            ("permission_error", Refusal::Permission),
            ("rate_limit_error", Refusal::RateLimit),
            ("api_error", Refusal::Api),
            ("overloaded_error", Refusal::Overloaded),
            ("timeout_error", Refusal::Timeout),
            ("not_found_error", Refusal::Other),
        ];
        let mut said = std::collections::HashSet::new();
        for (kind, refusal) in kinds {
            let error: AnthropicError = serde_json::from_value(
                serde_json::json!({"type": kind, "message": "a secret"}),
            )
            .unwrap();
            assert_eq!(Refusal::from(&error), refusal, "{kind}");
            let words = refusal.to_string();
            assert!(!words.contains("a secret"), "{words}");
            assert!(said.insert(words), "{kind} says what another does");
        }
    }
}
