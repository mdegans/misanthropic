//! [`Client`] for the Anthropic Messages API and related types.

#[allow(unused_imports)] // because lots of conditional compilation
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    env,
    num::NonZeroU16,
    sync::{Arc, LazyLock},
};

#[cfg(feature = "client")]
use reqwest::Url;
use serde::{Deserialize, Serialize};

#[allow(unused_imports)] // because lots of conditional compilation
use crate::{
    ApiVersion, Beta, Key, Prompt, UserProfileId, WorkspaceId, beta,
    key::{self, Sent},
    model::{self, Model, ModelInfo, Models},
    page::Query,
    response,
};
#[cfg(feature = "client")]
use crate::{Credential, credential};

#[cfg(all(feature = "batch", feature = "client"))]
use crate::batch::{self, IdentifiedBatchResult, Prompts};

#[cfg(feature = "client")]
use crate::utils::redact;

mod error_code;
pub use error_code::ErrorCode;

/// Result type for the client. See also [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Client for the Anthropic Messages API. Cheap to clone.
///
/// See [`Self::new`] for creating a new client and [`Self::message`] and
/// [`Self::stream`] to get started.
///
/// ## Which [credential] to use
///
/// - An API key: [`Self::new`].
/// - In CI, a cluster or a cloud, whose identity provider can say who your
///   code is, [Workload Identity Federation](crate::federation):
///   [`Self::from_credential`]. No secret to keep, and tokens are renewed.
/// - An access token you already have, for as long as it lasts:
///   [`Self::bearer`].
/// - Tokens from anywhere else: a [`credential::Source`] of your own, in
///   [`Self::from_credential`].
///
/// [credential]: <https://platform.claude.com/docs/en/manage-claude/authentication>
#[derive(Clone)]
#[cfg(feature = "client")]
pub struct Client {
    /// Inner [`reqwest::Client`]. It is **not necessary** to set the API key
    /// or the `anthropic-version` header on a custom client.
    ///
    /// ## Note:
    /// - The `anthropic-version` header is **set automatically on
    ///   requests**, from [`Self::api_version`].
    /// - The [`Credential`] is **set automatically on requests**. Set
    ///   [`Self::credential`] to change it.
    /// - **Do not use** `client.inner.get` directly. Use [`Self::get_raw`]
    ///   instead to safely set the [`Credential`] as sensitive.
    /// - The default client **refuses a redirect to another host**, scheme or
    ///   port, which would hand it the [`Key`]: [`reqwest`] strips only the
    ///   standard credential headers, not `x-api-key`. Give one of your own a
    ///   [`redirect::Policy`](reqwest::redirect::Policy) that does the same,
    ///   or `Policy::none()`. It is not only for the [`Key`]: under
    ///   [`reqwest`]'s own policy a `307` or `308` sends **the whole request
    ///   body**, prompts and all, on to the new host, whatever the credential.
    /// - With the `rustls-tls` feature, [`Self::new`] trusts Mozilla's root
    ///   certificates, compiled in. A client you build yourself trusts the
    ///   platform's, and building it **fails where there are none**, such as
    ///   a `FROM scratch` container, unless given roots with
    ///   [`tls_certs_only`](reqwest::ClientBuilder::tls_certs_only).
    ///
    /// To set a timeout, say, and keep both the compiled-in roots and the
    /// [`Credential`] where it belongs, add the `webpki-root-certs` crate:
    ///
    /// ```rust
    /// # #[cfg(feature = "rustls-tls")] {
    /// use misanthropic::{Client, exports::reqwest};
    /// use webpki_root_certs::TLS_SERVER_ROOT_CERTS;
    ///
    /// // Mozilla trusts this root for `.tr` names only, a limit reqwest can't
    /// // apply, so leave it out, as `Client::new` does.
    /// const TR_ONLY: &[u8] = b"TUBITAK Kamu SM SSL Kok Sertifikasi - Surum 1";
    ///
    /// let roots = TLS_SERVER_ROOT_CERTS
    ///     .iter()
    ///     .filter(|der| !der.windows(TR_ONLY.len()).any(|w| w == TR_ONLY))
    ///     .map(|der| reqwest::Certificate::from_der(der))
    ///     .collect::<Result<Vec<_>, _>>()?;
    ///
    /// let mut client = Client::new("x".repeat(108))?;
    /// client.inner = reqwest::Client::builder()
    ///     .redirect(reqwest::redirect::Policy::none())
    ///     .timeout(std::time::Duration::from_secs(600))
    ///     .tls_certs_only(roots)
    ///     .build()?;
    /// # }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub inner: reqwest::Client,
    /// [`Self::inner`]'s stand-in for plain `http` to a loopback host
    /// (`localhost`, `127.0.0.1`, `[::1]`). It ignores the system's proxy
    /// settings, as a proxy would be sent the [`Credential`] and the prompt in
    /// the clear. What you set on an `inner` of your own, like a timeout, you
    /// may want here too.
    pub loopback: reqwest::Client,
    /// What requests authenticate with. It can be set to another, from a
    /// [`Key`] or a [`credential::Source`] with `.into()`, which changes the
    /// requests of this [`Client`], not of its clones. They share a source,
    /// and its token, until then.
    pub credential: Credential,
    /// Custom endpoint for the Messages API. Defaults to [`Self::MESSAGES_URL`].
    pub messages_url: Arc<Url>,
    /// Custom endpoint for the Batch API. Defaults to [`Self::BATCH_URL`].
    pub batch_url: Arc<Url>,
    /// Custom endpoint for the Models API. Defaults to [`Self::MODELS_URL`].
    pub models_url: Arc<Url>,
    /// Custom endpoint for the token counting API. Defaults to
    /// [`Self::COUNT_TOKENS_URL`].
    pub count_tokens_url: Arc<Url>,
    /// Custom endpoint for the Files API. Defaults to [`Self::FILES_URL`].
    pub files_url: Arc<Url>,
    /// Custom endpoint for the Skills API. Defaults to [`Self::SKILLS_URL`].
    pub skills_url: Arc<Url>,
    /// The [`Beta`] flags sent in the `anthropic-beta` header of every
    /// request (see [`Self::request_raw`]); none by default, and then no
    /// header is sent. Add to them with [`Self::beta`].
    pub betas: Arc<BTreeSet<Beta>>,
    /// The API version requests ask for, in the `anthropic-version` header.
    /// Defaults to `2023-06-01`, which a later release may change (see
    /// [`ApiVersion`]). A request that sets a parameter this version removed
    /// is refused before it is sent ([`Error::RemovedParameter`]). Set with
    /// [`Self::api_version`].
    pub api_version: ApiVersion,
    /// The workspace requests run in, in the `anthropic-workspace-id`
    /// header; `None`, the default, sends no header. Set with
    /// [`Self::workspace_id`].
    pub workspace_id: Option<WorkspaceId>,
    /// The end customer requests are for, in the `anthropic-user-profile-id`
    /// header; `None`, the default, sends no header. Only messages, token
    /// counts and batches use it. Set with
    /// [`Self::user_profile_id`].
    pub user_profile_id: Option<UserProfileId>,
}

/// Claude client. Uses the Messages API.
#[cfg(feature = "client")]
impl Client {
    /// The `User-Agent` of every request, but for those of an
    /// [`inner`](Self::inner) of your own.
    pub const USER_AGENT: &'static str =
        concat!(env!("CARGO_PKG_NAME"), "-", env!("CARGO_PKG_VERSION"));
    /// Default URL for the Messages API.
    pub const MESSAGES_URL: &'static str =
        "https://api.anthropic.com/v1/messages";
    /// Default URL for the Batch API.
    pub const BATCH_URL: &'static str =
        "https://api.anthropic.com/v1/messages/batches";
    /// Default URL for the Models API.
    pub const MODELS_URL: &'static str = "https://api.anthropic.com/v1/models";
    /// Default URL for the token counting API.
    pub const COUNT_TOKENS_URL: &'static str =
        "https://api.anthropic.com/v1/messages/count_tokens";
    /// Default URL for the [Files API](crate::files).
    pub const FILES_URL: &'static str = "https://api.anthropic.com/v1/files";
    /// Default URL for the [Skills API](crate::skills).
    pub const SKILLS_URL: &'static str = "https://api.anthropic.com/v1/skills";

    /// Create a new [`Client`] from any type that can be converted into a
    /// [`Key`], like a [`String`] or a [`Vec`], but not a `&str`.
    ///
    /// # Panics
    ///
    /// As [`Self::from_credential`] does; never with the `rustls-tls` feature.
    // misanthropic/src/client.rs
    pub fn new<K>(key: K) -> std::result::Result<Self, key::InvalidKey>
    where
        K: TryInto<Key, Error = key::InvalidKey>,
    {
        Ok(Self::from_key(key.try_into()?))
    }

    /// Create a new [`Client`] that authenticates with an [access token]
    /// (`sk-ant-oat01-…`) where [`Self::new`] takes an API key. It is not
    /// renewed: see [`Self::from_credential`] for that. Nor is it sent over
    /// plain `http`, but to this machine: see [`Self::base_url`].
    ///
    /// ```rust
    /// # use misanthropic::Client;
    /// # let token = String::from("sk-ant-oat01-not-a-real-token");
    /// let client = Client::bearer(token)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// [access token]: <https://platform.claude.com/docs/en/manage-claude/authentication>
    ///
    /// # Panics
    ///
    /// As [`Self::from_credential`] does.
    pub fn bearer(
        token: String,
    ) -> std::result::Result<Self, key::InvalidToken> {
        Ok(Self::from_key(Key::bearer(token)?))
    }

    /// Create a new [`Client`] with the given [`Key`].
    ///
    /// # Panics
    ///
    /// As [`Self::from_credential`] does.
    pub fn from_key(key: Key) -> Self {
        Self::from_credential(key)
    }

    /// Create a new [`Client`] with any [`Credential`]: a
    /// [`Federation`](crate::Federation), a [`credential::Source`] of your
    /// own, or a [`Key`].
    ///
    /// A source is asked for a token at the first request, and for the next
    /// before that one runs out. Clones share the token.
    ///
    /// If the API refuses a token sooner (a `401`), and it is more than a
    /// minute old, the next request gets a new one. A request for a message, a
    /// stream or a token count, one that only reads, and one that deletes or
    /// cancels is itself sent once more with it. **One that creates** a batch,
    /// a file or a skill is not, nor one with
    /// [MCP servers](Prompt::add_mcp_server), whose tools act on other
    /// systems, nor [`Self::post`]: the API does nothing for a refused token,
    /// but something on the way could have passed the request on before it
    /// answered. Its error says so ([`ErrorInfo::token_replaced`]).
    ///
    /// ```rust
    /// use misanthropic::{Client, Federation, federation::IdentityToken};
    ///
    /// let client = Client::from_credential(Federation::new(
    ///     "fdrl_...",
    ///     "00000000-0000-0000-0000-000000000000",
    ///     IdentityToken::file("/var/run/secrets/anthropic.com/token"),
    /// ));
    /// ```
    ///
    /// # Panics
    ///
    /// Without the `rustls-tls` feature, if another crate turned on
    /// [`reqwest`]'s own TLS and the host has no certificate store (a `FROM
    /// scratch` container): `reqwest` then trusts the platform's roots, and
    /// can't build a client if there are none.
    pub fn from_credential<C>(credential: C) -> Self
    where
        C: Into<Credential>,
    {
        #[cfg(feature = "log")]
        {
            log::debug!(concat!(
                "Creating ",
                env!("CARGO_PKG_NAME"),
                " client..."
            ));
            log::debug!(concat!("Crate version: ", env!("CARGO_PKG_VERSION")));
            log::debug!("Anthropic version: {}", ApiVersion::default());
        }

        Self {
            inner: build(http()),
            loopback: build(loopback_http()),
            credential: credential.into(),
            messages_url: Arc::new(Url::parse(Self::MESSAGES_URL).unwrap()),
            batch_url: Arc::new(Url::parse(Self::BATCH_URL).unwrap()),
            models_url: Arc::new(Url::parse(Self::MODELS_URL).unwrap()),
            count_tokens_url: Arc::new(
                Url::parse(Self::COUNT_TOKENS_URL).unwrap(),
            ),
            files_url: Arc::new(Url::parse(Self::FILES_URL).unwrap()),
            skills_url: Arc::new(Url::parse(Self::SKILLS_URL).unwrap()),
            betas: Arc::default(),
            api_version: ApiVersion::default(),
            workspace_id: None,
            user_profile_id: None,
        }
    }

    /// Ask for this [`ApiVersion`] in the `anthropic-version` header of every
    /// request, in place of the [default](ApiVersion::default). Set it even
    /// to the default if you depend on it: a later release may change that.
    ///
    /// [`ApiVersion::V2026_10_21`] removed the sampling parameters, and a
    /// client on it refuses a request that sets one
    /// ([`Error::RemovedParameter`]).
    ///
    /// ```rust
    /// # use misanthropic::{ApiVersion, Client};
    /// let client = Client::new("x".repeat(108))?
    ///     .api_version(ApiVersion::LATEST);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn api_version(mut self, version: ApiVersion) -> Self {
        self.api_version = version;
        self
    }

    /// Add a [`Beta`] flag to the `anthropic-beta` header sent on every
    /// request. Flags accumulate: a second call adds to the first, a flag
    /// added twice is sent once, and the header lists them in a fixed
    /// order. A string names a flag by its id (a comma-separated list adds
    /// each of its flags); to drop flags, set the public `betas` field.
    ///
    /// Nothing sets a flag for you, and the API is what decides whether one
    /// is allowed: an id it does not know, or one your organization has no
    /// access to, is answered with a `400`. A [`Client`] clones cheaply, so
    /// a request that needs other flags can go through
    /// `client.clone().beta(…)`.
    ///
    /// ```rust
    /// # use misanthropic::{Beta, Client};
    /// let client = Client::new("x".repeat(108))?
    ///     .beta(Beta::InterleavedThinking)
    ///     .beta("some-feature-2026-01-01");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn beta<B>(mut self, beta: B) -> Self
    where
        B: Into<Beta>,
    {
        Arc::make_mut(&mut self.betas).extend(beta::flags(beta.into()));
        self
    }

    /// [`Self::beta`] for each of `betas`.
    pub fn betas<I>(self, betas: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<Beta>,
    {
        betas.into_iter().fold(self, Self::beta)
    }

    /// Run requests in this [workspace], in place of any set before. A
    /// Developer API key scoped to the organization needs one on every
    /// request; any other credential belongs to one workspace, and can leave
    /// it out. An empty id is an error at the first request.
    ///
    /// ```rust
    /// # use misanthropic::Client;
    /// let client = Client::new("x".repeat(108))?
    ///     .workspace_id("wrkspc_01AbCdEfGhJkLmNpQrStUvWx");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// [workspace]: <https://platform.claude.com/docs/en/manage-claude/api-keys#select-a-workspace>
    pub fn workspace_id<W>(mut self, id: W) -> Self
    where
        W: Into<WorkspaceId>,
    {
        self.workspace_id = Some(id.into());
        self
    }

    /// [Attribute] requests to this end customer, in place of any set
    /// before, so that a safety restriction can apply to them and not to
    /// your whole organization. A [`Client`] clones cheaply and shares its
    /// connections, so make one per request:
    ///
    /// ```rust,no_run
    /// # use misanthropic::{Client, Prompt, UserProfileId};
    /// # async fn serve(
    /// #     client: Client,
    /// #     customer: UserProfileId,
    /// #     prompt: Prompt,
    /// # ) -> misanthropic::client::Result<()> {
    /// let reply = client
    ///     .clone()
    ///     .user_profile_id(customer)
    ///     .message(&prompt)
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// It covers messages, token counts and whole batches; other endpoints
    /// ignore it. An empty id is an error at the first request. To have the customer pay as well, see
    /// [`Prompt::billing_policy`].
    ///
    /// [Attribute]: <https://platform.claude.com/docs/en/manage-claude/user-profiles/attribute-requests>
    pub fn user_profile_id<U>(mut self, id: U) -> Self
    where
        U: Into<UserProfileId>,
    {
        self.user_profile_id = Some(id.into());
        self
    }

    /// Set a custom base URL for all API endpoints.
    ///
    /// Each endpoint's path is appended to the base's, so a gateway mounted
    /// under a path works: `https://gw.example/anthropic` serves messages at
    /// `https://gw.example/anthropic/v1/messages`. Useful for pointing at
    /// Ollama's Anthropic-compatible endpoint, proxies, or test servers.
    ///
    /// A second base takes the place of the first, path and all. Endpoint
    /// query strings are kept, and the base's is added to each (so that of a
    /// first base stays, but for what the second has of the same name).
    ///
    /// Use `https` for anything but this machine. An access token, or any
    /// [renewable](credential::Source) credential, is never sent over plain
    /// `http` to another ([`Error::InsecureUrl`]). **An API key is**, for the
    /// sake of compatible servers on a local network, which mostly take any:
    /// everyone on the way can read a real one, and the prompts.
    ///
    /// Nor can the URL have a user name or a password if the credential is a
    /// token ([`Error::UrlLogin`]): both go in the `Authorization` header.
    ///
    /// Accepts anything [`reqwest::IntoUrl`] does — `&str`, `String`, or an
    /// already-parsed [`Url`], the last of which skips a redundant reparse.
    ///
    /// ```rust,no_run
    /// # use misanthropic::Client;
    /// let client = Client::new("x".repeat(108))?
    ///     .base_url("http://localhost:11434")?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn base_url(
        mut self,
        base: impl reqwest::IntoUrl,
    ) -> reqwest::Result<Self> {
        let base = base.into_url()?;

        let rebase = |endpoint: &mut Arc<Url>, default: &str| {
            let default = Url::parse(default).expect("one of our constants");
            let mut url = Url::clone(endpoint);
            // Without the path of a base set before.
            if url.path().ends_with(default.path()) {
                url.set_path(default.path());
            }
            *endpoint = Arc::new(rebase(&base, &url));
        };

        rebase(&mut self.messages_url, Self::MESSAGES_URL);
        rebase(&mut self.batch_url, Self::BATCH_URL);
        rebase(&mut self.models_url, Self::MODELS_URL);
        rebase(&mut self.count_tokens_url, Self::COUNT_TOKENS_URL);
        rebase(&mut self.files_url, Self::FILES_URL);
        rebase(&mut self.skills_url, Self::SKILLS_URL);

        Ok(self)
    }

    /// Create a [`reqwest::RequestBuilder`] with the [`Credential`] set as a
    /// sensitive header value. This fetches a token if it is due.
    ///
    /// Send it soon, and yourself: a token the API refuses is not replaced, as
    /// it is for every other method.
    pub async fn request_raw<U>(
        &self,
        method: reqwest::Method,
        url: U,
    ) -> Result<reqwest::RequestBuilder>
    where
        U: reqwest::IntoUrl,
    {
        let url = url.into_url()?;
        self.check_url(&url)?;
        let key = self.credential.key().await?;
        Ok(self.request_with(self.http_for(&url), &key, method, url))
    }

    /// Refuse a URL that would show the credential to others: see
    /// [`Self::base_url`]. The URLs are public and the credential can be
    /// swapped, so this is for every request.
    fn check_url(&self, url: &Url) -> Result<()> {
        if !self.credential.is_token() {
            return Ok(());
        }
        let host = || url.host_str().unwrap_or_default().into();
        if url.scheme() != "https" && !is_loopback_http(url) {
            return Err(Error::InsecureUrl { host: host() });
        }
        if has_login(url) {
            return Err(Error::UrlLogin { host: host() });
        }
        Ok(())
    }

    fn http_for(&self, url: &Url) -> &reqwest::Client {
        if is_loopback_http(url) {
            &self.loopback
        } else {
            &self.inner
        }
    }

    /// Send a request, with what `build` adds to it. If the API refuses a
    /// token that may have run out, send it once more with a new one, if
    /// `repeat` allows.
    pub(crate) async fn send<U, B>(
        &self,
        repeat: Repeat,
        method: reqwest::Method,
        url: U,
        build: B,
    ) -> Result<reqwest::Response>
    where
        U: reqwest::IntoUrl,
        B: FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    {
        let url = url.into_url()?;
        // Before a token is fetched for nothing.
        self.check_url(&url)?;
        let http = self.http_for(&url);
        let key = self.credential.key().await?;
        let request =
            build(self.request_with(http, &key, method, url)).build()?;
        // The body is shared, not copied.
        let again = (repeat == Repeat::Once && self.credential.is_renewed())
            .then(|| request.try_clone())
            .flatten();

        let sent = Sent::from(key.clone());
        let mut response = http
            .execute(request)
            .await
            .map_err(|e| unquoted(e, &sent))?;
        response.extensions_mut().insert(sent);
        if response.status() != reqwest::StatusCode::UNAUTHORIZED
            || !self.credential.reject(&key)
        {
            return Ok(response);
        }
        let request_id = response
            .headers()
            .get("request-id")
            .and_then(|id| as_request_id(id.to_str().ok()?))
            .filter(|id| !key::shares(id, key.read(), 8))
            .map(str::to_owned);
        #[cfg(feature = "log")]
        log::warn!(
            "The API refused the access token{}",
            credential::request(request_id.as_deref())
        );
        let Some(mut again) = again else {
            response.extensions_mut().insert(NotRepeated);
            return Ok(response);
        };
        let new = match self.credential.key().await {
            Ok(new) => new,
            Err(error) => {
                return Err(Error::TokenRefused { request_id, error });
            }
        };
        let (name, credential) = new.header();
        // A source can go from one kind of key to the other. Else it is only
        // replaced, which leaves it in its place.
        if key.is_bearer() != new.is_bearer() {
            again.headers_mut().remove(key.header().0);
        }
        again.headers_mut().insert(name, credential);
        let sent = Sent::from(new);
        let mut response =
            http.execute(again).await.map_err(|e| unquoted(e, &sent))?;
        response.extensions_mut().insert(sent);
        #[cfg(feature = "log")]
        log::info!(
            "The API answered {} to a new access token{}",
            response.status(),
            request_id
                .map(|id| format!(" (after request {id})"))
                .unwrap_or_default()
        );
        Ok(response)
    }

    /// A request with every header of the client's.
    fn request_with(
        &self,
        http: &reqwest::Client,
        key: &Key,
        method: reqwest::Method,
        url: Url,
    ) -> reqwest::RequestBuilder {
        #[cfg(feature = "log")]
        {
            if !matches!(method, reqwest::Method::POST) {
                // We log in the post method for POST requests.
                log::debug!("{}({})", method, without_login(&url));
            }
        }

        let (name, credential) = key.header();
        let builder = http
            .request(method, url)
            .header(name, credential)
            .header("anthropic-version", self.api_version.as_str());

        // Inject the optional headers here — the single chokepoint every GET
        // and POST routes through — so all requests pick them up. A value
        // that no header can hold is an error from `send`, not a panic, and
        // an empty id is made into one: it would name nobody in silence.
        fn header_value(id: &str) -> &str {
            if id.is_empty() { "\n" } else { id }
        }
        let workspace_id = self.workspace_id.as_ref().map(WorkspaceId::as_str);
        let user_profile_id =
            self.user_profile_id.as_ref().map(UserProfileId::as_str);
        [
            ("anthropic-beta", beta::header(&self.betas).as_deref()),
            ("anthropic-workspace-id", workspace_id.map(header_value)),
            (
                "anthropic-user-profile-id",
                user_profile_id.map(header_value),
            ),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .fold(builder, |builder, (name, value)| {
            builder.header(name, value)
        })
    }

    /// Send a GET request with the [`Credential`] set as a sensitive header
    /// value. Any answer is `Ok`, whatever its status.
    pub async fn get_raw<U>(&self, url: U) -> Result<reqwest::Response>
    where
        U: reqwest::IntoUrl,
    {
        let method = reqwest::Method::GET;
        self.send(Repeat::Once, method, url, |request| request)
            .await
    }

    /// Send a GET and return the response body as a `String`.
    ///
    /// On non-OK statuses, attempts to parse the body as an
    /// [`AnthropicError`]. If that fails (e.g. because an edge proxy
    /// returned an HTML error page, a Cloudflare challenge, a
    /// rate-limit plaintext response, or anything else the API
    /// doesn't normally emit), surfaces an [`Error::NonJsonResponse`]
    /// carrying the HTTP status and the first few KB of the body.
    /// This keeps the opaque reqwest `"error decoding response body"`
    /// out of callers' error chains and gives operators something to
    /// grep for when an upstream misbehaves.
    ///
    /// When the `log` feature is enabled, the full body is emitted at
    /// `debug!` level — matching the `RECV:{body}` pattern used by
    /// `request_json` for POST responses. Previously GETs logged only
    /// the request URL.
    pub(crate) async fn get<U>(&self, url: U) -> Result<Body>
    where
        U: reqwest::IntoUrl,
    {
        ok_body(self.get_raw(url).await?).await
    }

    /// Send a DELETE and return the response body.
    pub(crate) async fn delete(&self, url: Url) -> Result<Body> {
        let method = reqwest::Method::DELETE;
        let send = self.send(Repeat::Once, method, url, |request| request);
        ok_body(send.await?).await
    }

    /// Send a POST request with the [`Credential`] set as a sensitive header
    /// value. Any answer is `Ok`, whatever its status.
    ///
    /// It is sent once, as is [`Self::post`]: this can't tell what it creates,
    /// so one whose token is refused (a `401`) is yours to repeat. See
    /// [`Self::from_credential`].
    pub async fn post_raw<U, B>(
        &self,
        url: U,
        body: B,
    ) -> Result<reqwest::Response>
    where
        U: reqwest::IntoUrl,
        B: serde::Serialize,
    {
        self.post_json(Repeat::Never, url, body).await
    }

    async fn post_json<U, B>(
        &self,
        repeat: Repeat,
        url: U,
        body: B,
    ) -> Result<reqwest::Response>
    where
        U: reqwest::IntoUrl,
        B: serde::Serialize,
    {
        let url: reqwest::Url = url.into_url()?;
        // Before it is logged.
        self.check_url(&url)?;

        // The copy to redact is made only for a reader: a body can be large.
        #[cfg(feature = "log")]
        if log::log_enabled!(log::Level::Debug) {
            if let Ok(json) = serde_json::to_string_pretty(&body) {
                log::debug!("POST({}):{}", without_login(&url), redact(&json));
            } else {
                log::warn!("Could not serialize body. Request will fail.");
            }
        }

        let method = reqwest::Method::POST;
        self.send(repeat, method, url, |request| request.json(&body))
            .await
    }

    /// Same as [`Self::post_raw`] but a non-OK status is an error. Parses
    /// [`AnthropicError`]s.
    ///
    /// On non-OK statuses, attempts to parse the body as an
    /// [`AnthropicError`]. If that fails (edge proxy returned HTML,
    /// plaintext rate-limit notice, Cloudflare challenge, …), surfaces
    /// an [`Error::NonJsonResponse`] with the HTTP status and a
    /// truncated body snippet — mirroring `Self::get`'s behaviour so
    /// operators get the same diagnostic signal for POST and GET
    /// failures.
    ///
    /// Refuses, before sending, a body that sets a parameter the client's
    /// [`ApiVersion`] removed ([`Error::RemovedParameter`]).
    /// [`Self::post_raw`] does not check.
    pub async fn post<U, B>(&self, url: U, body: B) -> Result<reqwest::Response>
    where
        U: reqwest::IntoUrl,
        B: serde::Serialize,
    {
        self.post_checked(Repeat::Never, url, body).await
    }

    /// [`Self::post`], and once more if `repeat` allows.
    async fn post_checked<U, B>(
        &self,
        repeat: Repeat,
        url: U,
        body: B,
    ) -> Result<reqwest::Response>
    where
        U: reqwest::IntoUrl,
        B: serde::Serialize,
    {
        let body = serde_json::to_value(body)?;
        self.api_version.check(&body)?;
        accepted(self.post_json(repeat, url, body).await?).await
    }

    /// [All available models], newest first, following every page. [`Models`]
    /// is a thin wrapper around a `Vec` of [`ModelInfo`] and derefs to it.
    ///
    /// Active and deprecated models; for the retired ones, or one page at a
    /// time, see [`Self::models_page`].
    ///
    /// [All available models]: <https://platform.claude.com/docs/en/api/models/list>
    pub async fn models(&self) -> Result<Models> {
        /// The most the API gives, and far more models than there are.
        const LIMIT: u16 = 1000;

        let mut models = Models::default();
        let mut query = Some(Query::default().limit(LIMIT));
        while let Some(asked) = query {
            let page = self.models_page(asked.clone()).await?;
            query = page.following(&asked)?;
            models.append(page);
        }
        Ok(models)
    }

    /// One [`Page`](crate::Page) of the models, newest first, by a
    /// [`model::Query`] or a [`page::Query`](crate::page::Query);
    /// [`Self::models`] collects them all.
    ///
    /// ```no_run
    /// # use misanthropic::model::{Lifecycle, Query};
    /// # async fn list(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// let retired = client
    ///     .models_page(Query::default().lifecycle(Lifecycle::Retired))
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn models_page<Q>(&self, query: Q) -> Result<Models>
    where
        Q: Into<model::Query>,
    {
        let mut url = (*self.models_url).clone();
        query.into().append_to(&mut url);
        // `get` reads the body, logs it, and surfaces non-JSON error bodies
        // as `Error::NonJsonResponse`, so we only have to deal with parse
        // failures on an OK body.
        parse_json(&self.get(url).await?, "model::Models")
    }

    /// [One model], by its id. An alias answers with the model it stands
    /// for (`claude-haiku-4-5` with `claude-haiku-4-5-20251001`), and an id
    /// the API doesn't serve is a [`NotFound`](AnthropicError::NotFound)
    /// error.
    ///
    /// ```no_run
    /// # use misanthropic::{Client, Id};
    /// # async fn check(client: Client) -> misanthropic::client::Result<()> {
    /// let info = client.model(Id::Opus56).await?;
    /// assert!(info.capabilities.async_tools.supported);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [One model]: <https://platform.claude.com/docs/en/api/models/retrieve>
    pub async fn model<M>(&self, id: M) -> Result<ModelInfo>
    where
        M: Into<Model>,
    {
        let url = under(&self.models_url, [id.into().name()])?;
        parse_json(&self.get(url).await?, "model::ModelInfo")
    }

    /// Post a request to the Messages API.
    ///
    /// `prompt` can be a [`Request`] (as an example) or anything that can be
    /// serialized but it should conform to the Messages API. The return will be
    /// either a [`Response`] of a single [`response::Message`] or a [`Stream`]
    /// of events depending on whether `stream` is set to `true` in the
    /// `prompt`, and the server heeds it: an answer that says it is JSON or
    /// HTML is not read as a stream.
    ///
    /// See also [`Self::message`] and [`Self::stream`] for convenience methods
    /// as well as [`Self::request_custom`] for a custom URL.
    ///
    /// [`Response`]: crate::Response
    /// [`Request`]: crate::prompt
    /// [`Message`]: crate::response::Message
    /// [`Stream`]: crate::Stream
    pub async fn request<P>(&self, prompt: P) -> Result<crate::Response>
    where
        P: Serialize,
    {
        self.request_custom(prompt, self.messages_url.as_str())
            .await
    }

    /// Post a [`request`] to a custom URL. This is useful for testing or for
    /// using a different Messages compatible endpoint.
    ///
    /// [`request`]: Self::request
    pub async fn request_custom<P, U>(
        &self,
        prompt: P,
        url: U,
    ) -> Result<crate::Response>
    where
        P: Serialize,
        U: reqwest::IntoUrl,
    {
        let json = serde_json::to_value(prompt)?;
        let streaming = json["stream"].as_bool().unwrap_or(false);
        // The calls of an MCP server's tools act on other systems.
        let mcp = json["mcp_servers"].as_array();
        let repeat = match mcp.is_some_and(|servers| !servers.is_empty()) {
            true => Repeat::Never,
            false => Repeat::Once,
        };
        let response = self.post_checked(repeat, url, json).await?;
        // Now: reading the body consumes the response, headers and all.
        let sent = sent(&response);
        let meta = response_meta(response.headers(), &sent);
        let retry_after = parse_retry_after(response.headers());
        let should_retry = parse_should_retry(response.headers());

        if streaming && !is_no_stream(response.headers()) {
            #[cfg(feature = "log")]
            {
                log::debug!("RECV:Stream");
            }

            // Get a stream and wrap it in our stream type.
            Ok(crate::Response::Stream {
                stream: crate::Stream::answering(
                    sent,
                    crate::sse::events(response.bytes_stream()),
                )
                .with_meta(meta),
            })
        } else {
            // Get body as JSON.
            let body = response.bytes().await.map_err(unnamed)?;

            // Log the *raw* response body before deserialization. Parsing into
            // a [`response::Message`] constructs [`crate::CowStr`]s, which
            // sanitize content under the `langsan` feature, so this is the only
            // place we can see exactly what the API sent. We round-trip through
            // [`serde_json::Value`] (plain `String`s, never sanitized) purely to
            // pretty-print; on failure we fall back to a lossy string so the
            // bytes are never hidden.
            #[cfg(feature = "log")]
            if log::log_enabled!(log::Level::Debug) {
                let body = serde_json::from_slice::<serde_json::Value>(&body)
                    .as_ref()
                    .ok()
                    .and_then(|v| serde_json::to_string_pretty(v).ok())
                    .unwrap_or_else(|| {
                        String::from_utf8_lossy(&body).into_owned()
                    });
                log::debug!("RECV:{}", sent.logged(&body));
            }

            // Get a single response message.
            Ok(crate::Response::Message {
                message: match serde_json::from_slice(&body) {
                    Ok(msg) => response::Message::with_meta(msg, meta),
                    Err(e) => {
                        let body = String::from_utf8_lossy(&body);
                        #[cfg(feature = "log")]
                        {
                            log::error!(
                                "ERROR:Could not parse {} from JSON: {}",
                                stringify!(response::Message),
                                sent.logged(&body)
                            );
                        }

                        // Some servers send one with a 200.
                        if let Ok(mut error) = body_error(&body) {
                            error.info_mut().set_meta(meta);
                            error.info_mut().should_retry = should_retry;
                            error.set_retry_after(retry_after);
                            error.leave_out(&sent);
                            return Err(error.into());
                        }
                        return Err(parse_error(e, &body, &sent));
                    }
                },
            })
        }
    }

    /// Make a [`request`] to the Messages API forcing `stream=false`. This
    /// function will always return a single [`response::Message`].
    ///
    /// [`request`]: Self::request
    pub async fn message<P>(&self, prompt: P) -> Result<response::Message>
    where
        P: Serialize,
    {
        let json = with_stream(prompt, false)?;

        if let crate::Response::Message { message } = self.request(json).await?
        {
            // We have a message.
            Ok(message)
        } else {
            // This should never really happen. If it does the server is
            // misbehaving. However as a policy we don't panic in this crate
            // except in `unwrap` functions like `unwrap_message`.

            let error = Error::UnexpectedResponse {
                message: "Expected a message, got a stream.",
            };

            #[cfg(feature = "log")]
            {
                log::error!("{}", error);
            }

            Err(error)
        }
    }

    /// Make a [`request`] to the Messages API forcing `stream=true`. This
    /// function will always return a [`crate::Stream`]. A server that answers
    /// with a whole message all the same is an [`Error::UnexpectedResponse`];
    /// [`request`] takes either.
    ///
    /// [`request`]: Self::request
    pub async fn stream<P>(&self, prompt: P) -> Result<crate::Stream>
    where
        P: Serialize,
    {
        let json = with_stream(prompt, true)?;

        if let crate::Response::Stream { stream } = self.request(json).await? {
            Ok(stream)
        } else {
            #[cfg(feature = "log")]
            {
                log::error!("Expected a stream, got a message.");
            }

            Err(Error::UnexpectedResponse {
                message: "Expected a stream, got a message.",
            })
        }
    }

    /// Make a batch request of [`Prompts`] to the Messages API. This allows
    /// sending multiple prompts at once at lower cost. Batches take up to 24
    /// hours to process.
    ///
    /// Unique [`batch::Id`]s are generated for each prompt in the batch. These
    /// can be used to track the progress of the batch.
    ///
    /// The prompt type `P` can be any [`Serialize`] type — typically
    /// [`Prompt`] or [`CachedPrompt`](crate::CachedPrompt). Its
    /// [`stream`](Prompt::stream) is not sent: nothing streams in a batch.
    ///
    /// [`Prompts`]: crate::batch::Prompts
    #[cfg(feature = "batch")]
    pub async fn batch<P>(
        &self,
        prompts: impl IntoIterator<Item = P>,
    ) -> Result<batch::Pending<P>>
    where
        P: Serialize,
    {
        self.submit(prompts.into_iter().collect()).await
    }

    /// Same as [`Self::batch`] but with your own [`batch::Id`]s, or anything
    /// that may be one:
    ///
    /// ```no_run
    /// # async fn run(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// use misanthropic::Prompt;
    ///
    /// let pending = client
    ///     .tagged_batch([
    ///         ("order_42", Prompt::user("Hi!")),
    ///         ("order_43", Prompt::user("Hello?")),
    ///     ])
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// An id the API doesn't take, or one given twice, is an
    /// [`Error::BatchId`], and nothing is sent.
    #[cfg(feature = "batch")]
    pub async fn tagged_batch<P, It, Id>(
        &self,
        prompts: It,
    ) -> Result<batch::Pending<P>>
    where
        P: Serialize,
        It: IntoIterator<Item = (Id, P)>,
        Id: TryInto<batch::Id>,
        batch::IdError: From<Id::Error>,
    {
        self.submit(Prompts::tagged(prompts)?).await
    }

    /// Send a batch, without the `stream` of any prompt: the API refuses each
    /// that has one, and only says so once the batch has ended.
    #[cfg(feature = "batch")]
    async fn submit<P>(&self, prompts: Prompts<P>) -> Result<batch::Pending<P>>
    where
        P: Serialize,
    {
        let mut body = serde_json::to_value(&prompts)?;
        body["requests"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter_map(|request| request["params"].as_object_mut())
            .for_each(|params| drop(params.remove("stream")));
        let response = self.post(self.batch_endpoint([])?, body).await?;
        let meta = parse_body(response, "batch::Metadata").await?;

        Ok(batch::Pending { prompts, meta })
    }

    /// Poll the status of a [`Pending`] batch request. This update the metadata
    /// with the latest status of the [`Batch`]. If the batch is ready, the
    /// results are downloaded and returned in a [`batch::Ready`] variant.
    ///
    /// [`Pending`]: crate::batch::Pending
    ///
    /// The prompt type `P` does not need to be [`Serialize`] — polling only
    /// downloads results, it never re-serializes prompts.
    ///
    /// The results come from [`Self::batch_url`], whatever URL the API gives
    /// for them ([`Pending::results_url`](batch::Pending::results_url)).
    ///
    /// An error hands the batch back ([`batch::Error`]). Poll again if its
    /// `client_error` [is retryable](Error::is_retryable). Any other comes
    /// back at every poll: [`Error::NoBatchResults`], for a batch that ended
    /// and whose results are gone, but also a `404` for one that was deleted,
    /// or a `401` for a key that was revoked. Keep the batch and stop, as a
    /// key can be replaced.
    ///
    /// [`Batch`]: batch::Batch
    // The `Ok` variant (`Batch<P>`) carries the same `Pending<P>` the `Err`
    // variant does, so boxing the error would shrink this `Result` by
    // nothing at all — see `batch::tests::boxing_batch_error_would_not_
    // shrink_the_result`. Boxing would also cost the caller the direct
    // `Err(batch::Error { client_error, pending })` destructuring that is
    // the whole point of the type.
    #[allow(clippy::result_large_err)]
    #[cfg(feature = "batch")]
    pub async fn batch_poll<P>(
        &self,
        mut pending: batch::Pending<P>,
    ) -> std::result::Result<batch::Batch<P>, batch::Error<P>> {
        use batch::{Batch, Ready};

        // Every fallible step below hands `pending` back in the error rather
        // than dropping it. A batch costs real money to submit and cannot be
        // rebuilt from its `Id`, so losing it to a transient gateway 503 is
        // not an acceptable failure mode. See `batch::Error`.
        macro_rules! bail {
            ($result:expr, $pending:expr) => {
                match $result {
                    Ok(value) => value,
                    Err(client_error) => {
                        return Err(batch::Error {
                            client_error: client_error.into(),
                            pending: $pending,
                        });
                    }
                }
            };
        }

        // Both before the answer replaces the metadata, id and all.
        let id = pending.meta.id.as_str();
        let results = self.batch_endpoint([id, "results"]);
        let url = bail!(self.batch_endpoint([id]), pending);
        let results = bail!(results, pending);

        // Update the metadata with the latest status. `get` returns the
        // body as text and already surfaces non-JSON error bodies via
        // `Error::NonJsonResponse`, so any failure here is an actual
        // parse error on a body that was at least plausible JSON.
        let meta_body = bail!(self.get(url).await, pending);
        pending.meta = bail!(parse_json(&meta_body, "batch::Meta"), pending);

        // Its URL says that the results are there. It is not where they are
        // fetched: it could name any host, which would be sent the credential,
        // and behind a gateway it is not the gateway's.
        if pending.results_url().is_some() {
            // Download the json lines file with `IdentifiedBatchResult`s.
            let response = bail!(self.get(results).await, pending);

            // A line that does not parse is skipped, not fatal: the results
            // it came with are paid for. `Ready::iter_missing` shows whose
            // it was.
            let results: Vec<_> = response
                .lines()
                .filter_map(|line| match IdentifiedBatchResult::parse(line) {
                    Ok(IdentifiedBatchResult { id, result }) => {
                        Some((id, result))
                    }
                    #[allow(unused_variables)]
                    Err(e) => {
                        // This should almost never happen. If it does
                        // the server is likely misbehaving.
                        #[cfg(feature = "log")]
                        {
                            log::error!(
                                "Could not parse line from batch result `{}` because: {}",
                                response.sent.logged(line),
                                parse_error(e, line, &response.sent)
                            );
                        }
                        None
                    }
                })
                .collect();

            #[cfg(feature = "log")]
            if results.len() != pending.prompts.len() {
                log::warn!(
                    "Expected {} results, got {}.",
                    pending.prompts.len(),
                    results.len()
                );
            }

            // The batch is now ready.
            return Ok(Batch::Ready(Ready::new(pending, results)));
        }

        // Ended with nothing to download. As `Pending`, a poll loop would
        // never end.
        if pending.is_done() {
            return Err(batch::Error {
                client_error: Error::NoBatchResults {
                    id: pending.meta.id.clone(),
                },
                pending,
            });
        }

        Ok(Batch::Pending(pending))
    }

    /// [Every batch] in the workspace, newest first, as a stream that fetches
    /// pages as it is read. For one page at a time, see
    /// [`Self::batches_page`].
    ///
    /// ```no_run
    /// # use futures::TryStreamExt;
    /// # async fn list(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// let mut batches = client.batches();
    /// while let Some(meta) = batches.try_next().await? {
    ///     println!("{}: {:?}", meta.id, meta.status);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [Every batch]: <https://platform.claude.com/docs/en/api/messages/batches/list>
    #[cfg(feature = "batch")]
    pub fn batches(
        &self,
    ) -> futures::stream::BoxStream<'_, Result<batch::Meta>> {
        /// Items per page: a few dozen kilobytes.
        const LIMIT: u16 = 100;

        futures::StreamExt::boxed(async_stream::try_stream! {
            let mut query = Some(Query::default());
            while let Some(asked) = query {
                let page =
                    self.batches_page(asked.clone().limit(LIMIT)).await?;
                let next = page.following(&asked);
                for meta in page {
                    yield meta;
                }
                query = next?;
            }
        })
    }

    /// One [`Page`](crate::Page) of the batches in the workspace, newest
    /// first. [`Page::next`](crate::Page::next) is the query for the one
    /// after it; [`Self::batches`] walks them all.
    ///
    /// ```no_run
    /// # use misanthropic::page::Query;
    /// # async fn list(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// let latest = client.batches_page(Query::default().limit(5)).await?;
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "batch")]
    pub async fn batches_page(&self, query: Query) -> Result<batch::Batches> {
        let mut url = self.batch_endpoint([])?;
        query.append_to(&mut url);
        parse_json(&self.get(url).await?, "batch::Batches")
    }

    /// The current [`batch::Meta`]data of `batch`, by its id, or by anything
    /// that has one: a [`Pending`](batch::Pending) or
    /// [`Ready`](batch::Ready) batch, or an earlier [`Meta`](batch::Meta).
    /// To collect the results too, use [`Self::batch_poll`].
    ///
    /// Not named `batch`, as [`Self::file`] is named for what it gets:
    /// [`Self::batch`] submits one, and this has neither the prompts nor the
    /// results of a [`Batch`](batch::Batch).
    #[cfg(feature = "batch")]
    pub async fn batch_meta<B>(&self, batch: B) -> Result<batch::Meta>
    where
        B: AsRef<str>,
    {
        let url = self.batch_endpoint([batch.as_ref()])?;
        parse_json(&self.get(url).await?, "batch::Meta")
    }

    /// The [results] of an ended `batch`, by its id, without the prompts
    /// ([`Self::batch_poll`] pairs them). Available for 29 days after the
    /// batch was created; before it ends, this is a
    /// [`NotFound`](AnthropicError::NotFound) error.
    ///
    /// All or nothing: one line that does not parse is an [`Error::Parse`].
    /// The batch need not be one this crate submitted.
    ///
    /// [results]: <https://platform.claude.com/docs/en/api/messages/batches/results>
    #[cfg(feature = "batch")]
    pub async fn batch_results<B>(
        &self,
        batch: B,
    ) -> Result<HashMap<batch::Id, batch::BatchResult>>
    where
        B: AsRef<str>,
    {
        let url = self.batch_endpoint([batch.as_ref(), "results"])?;
        let body = self.get(url).await?;
        body.lines()
            .map(|line| {
                let line = IdentifiedBatchResult::parse(line)
                    .map_err(|e| parse_error(e, line, &body.sent))?;
                Ok((line.id, line.result))
            })
            .collect()
    }

    /// [Cancel] a `batch` that is still processing, by its id. It is then
    /// [`Canceling`](batch::Status::Canceling): keep
    /// [polling](Self::batch_poll) until it ends, with the results of the
    /// requests that had already run and
    /// [`Canceled`](batch::BatchResult::Canceled) for the rest.
    ///
    /// Asking twice is fine. Canceling a batch that has ended is an
    /// [`InvalidRequest`](AnthropicError::InvalidRequest) error.
    ///
    /// [Cancel]: <https://platform.claude.com/docs/en/api/messages/batches/cancel>
    #[cfg(feature = "batch")]
    pub async fn batch_cancel<B>(&self, batch: B) -> Result<batch::Meta>
    where
        B: AsRef<str>,
    {
        let url = self.batch_endpoint([batch.as_ref(), "cancel"])?;
        #[cfg(feature = "log")]
        log::debug!("POST({})", without_login(&url));
        // The endpoint takes no body.
        let response = self
            // Canceling twice is fine.
            .send(Repeat::Once, reqwest::Method::POST, url, |request| {
                request.header(reqwest::header::CONTENT_LENGTH, 0)
            })
            .await?;
        parse_json(&ok_body(response).await?, "batch::Meta")
    }

    /// [Delete] an ended `batch` and its results, by its id. One still
    /// processing has to be [canceled](Self::batch_cancel) first, and end;
    /// until then this is an
    /// [`InvalidRequest`](AnthropicError::InvalidRequest) error. This cannot
    /// be undone: see [`Ready::iter_missing`](batch::Ready::iter_missing) and
    /// [`Ready::iter_unknown`](batch::Ready::iter_unknown).
    ///
    /// [Delete]: <https://platform.claude.com/docs/en/api/messages/batches/delete>
    #[cfg(feature = "batch")]
    pub async fn batch_delete<B>(&self, batch: B) -> Result<batch::Deleted>
    where
        B: AsRef<str>,
    {
        let url = self.batch_endpoint([batch.as_ref()])?;
        parse_json(&self.delete(url).await?, "batch::Deleted")
    }

    /// [`Self::batch_url`] with `segments` added to its path, each escaped,
    /// and no trailing slash: the API redirects one (a 307), which would
    /// upload a whole batch twice.
    #[cfg(feature = "batch")]
    fn batch_endpoint<const N: usize>(
        &self,
        segments: [&str; N],
    ) -> Result<Url> {
        under(&self.batch_url, segments)
    }

    /// Count the number of input tokens in a prompt without creating a message.
    ///
    /// This calls the `/v1/messages/count_tokens` endpoint and returns the
    /// [`TokenCount`](response::TokenCount), which derefs to the number.
    /// Useful for estimating costs or making decisions about prompt
    /// construction before sending a full request.
    ///
    /// Generation-side fields a [`Prompt`] carries (`max_tokens`,
    /// `temperature`, …) are stripped before posting — the endpoint rejects
    /// them as extra inputs, and `max_tokens` is always set on a [`Prompt`].
    /// So is a [`Thread::Create`], whose request is the whole conversation.
    /// A [`Thread::Continue`] is refused before it is sent
    /// ([`Error::InvalidInput`]): it has only the newest messages, and would
    /// be counted as if they were all.
    ///
    /// [`Thread::Create`]: crate::prompt::Thread::Create
    /// [`Thread::Continue`]: crate::prompt::Thread::Continue
    pub async fn count_tokens<P>(
        &self,
        prompt: P,
    ) -> Result<response::TokenCount>
    where
        P: Serialize,
    {
        // Fields the endpoint 400s on ("Extra inputs are not permitted"),
        // captured live 2026-06-11 by probing each Prompt field. Deny-list
        // (not allow-list) so an unknown future field still reaches the API
        // and fails loudly there rather than being dropped silently here.
        const NOT_COUNTABLE: &[&str] = &[
            // But see below.
            "thread",
            "max_tokens",
            "metadata",
            "stop_sequences",
            "stream",
            "temperature",
            "top_k",
            "top_p",
            "service_tier",
            "inference_geo",
            "container",
            "diagnostics",
            // Probed 2026-12-23. `resumption` is countable.
            "fallbacks",
            "fallback_credit_token",
            "server_timeout_minutes",
        ];

        let mut body = serde_json::to_value(prompt)?;
        if body["thread"]["type"] == "continue" {
            return Err(Error::InvalidInput {
                what: "start of a prompt to count: count the full \
                       conversation, not the continuation of a thread",
                value: body["thread"]["previous_message_id"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
            });
        }
        if let Some(map) = body.as_object_mut() {
            map.retain(|k, _| !NOT_COUNTABLE.contains(&k.as_str()));
        }

        let url = self.count_tokens_url.as_str();
        let response = self.post_checked(Repeat::Once, url, body).await?;
        let meta = response_meta(response.headers(), &sent(&response));
        let count: response::TokenCount =
            parse_body(response, "response::TokenCount").await?;

        Ok(response::TokenCount {
            meta: meta.into(),
            ..count
        })
    }
}

#[cfg(feature = "client")]
impl From<Key> for Client {
    fn from(key: Key) -> Self {
        Self::from_key(key)
    }
}

/// Maximum number of bytes of a non-JSON response body to preserve in
/// [`Error::NonJsonResponse`] and debug logs. Bodies longer than this are
/// truncated with a `... [N more bytes]` suffix so operators still know
/// how much content was elided.
#[cfg(any(feature = "client", test))]
const NON_JSON_BODY_SNIPPET_LEN: usize = 2048;

/// `endpoint`'s path and query, under `base` and after its.
#[cfg(feature = "client")]
pub(crate) fn rebase(base: &Url, endpoint: &Url) -> Url {
    let mut new = base.clone();
    // Both are escaped, which `path_segments_mut` would do again.
    let path = base.path();
    let path = path.strip_suffix('/').unwrap_or(path);
    new.set_path(&(path.to_owned() + endpoint.path()));
    if let Some(query) = endpoint.query() {
        new.set_query(Some(query));
        let ours: Vec<_> = base.query_pairs().into_owned().collect();
        let names: Vec<_> = ours.iter().map(|(name, _)| &**name).collect();
        let pairs = ours.iter().map(|(n, value)| (&**n, value.into()));
        crate::page::set_query(&mut new, &names, pairs);
    }
    new
}

/// `url` for the log, without a [login](has_login).
#[cfg(all(feature = "client", feature = "log"))]
pub(crate) fn without_login(url: &Url) -> std::borrow::Cow<'_, Url> {
    if !has_login(url) {
        return Cow::Borrowed(url);
    }
    let mut url = url.clone();
    // They fail only for a URL that has no host, and so no login.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Cow::Owned(url)
}

/// Where every HTTP client this crate builds gets its TLS setup, but for the
/// `DockerSandbox`'s, which trusts its own container's CA only.
#[cfg(feature = "client")]
pub(crate) fn builder() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    // Not the platform's certificate store: where there is none (a
    // `FROM scratch` container), `build` would fail.
    #[cfg(feature = "rustls-tls")]
    let builder = builder.tls_certs_only(mozilla_roots());
    builder
}

/// The client `builder` makes. It fails only as [`Client::from_credential`]
/// says that it panics.
#[cfg(feature = "client")]
pub(crate) fn build(builder: reqwest::ClientBuilder) -> reqwest::Client {
    builder
        .build()
        .expect("a TLS backend and its root certificates")
}

/// An HTTP client for JSON and credentials.
#[cfg(feature = "client")]
pub(crate) fn http() -> reqwest::ClientBuilder {
    use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};

    let json = HeaderValue::from_static("application/json");
    builder()
        .user_agent(Client::USER_AGENT)
        .default_headers(HeaderMap::from_iter([(CONTENT_TYPE, json)]))
        .redirect(same_origin())
}

/// [`http`], for plain `http` to this machine: see [`Client::loopback`].
#[cfg(feature = "client")]
pub(crate) fn loopback_http() -> reqwest::ClientBuilder {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

    // Whatever a resolver or a hosts file says it is. 0 is for the URL's port.
    let localhost: [SocketAddr; 2] = [
        (Ipv4Addr::LOCALHOST, 0).into(),
        (Ipv6Addr::LOCALHOST, 0).into(),
    ];
    http().no_proxy().resolve_to_addrs("localhost", &localhost)
}

/// Whether `url` is plain `http`, and can only be this machine.
#[cfg(feature = "client")]
pub(crate) fn is_loopback_http(url: &Url) -> bool {
    use url::Host;

    url.scheme() == "http"
        && match url.host() {
            Some(Host::Domain(name)) => name == "localhost",
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        }
}

/// Whether `url` has a user name or a password, which [`reqwest`] sends as an
/// `Authorization` of its own.
#[cfg(feature = "client")]
pub(crate) fn has_login(url: &Url) -> bool {
    !url.username().is_empty() || url.password().is_some()
}

/// Follow a redirect only within the scheme, host and port of the request,
/// as another would get its headers: the key among them.
#[cfg(feature = "client")]
fn same_origin() -> reqwest::redirect::Policy {
    /// [`reqwest`]'s own default.
    const LIMIT: usize = 10;

    reqwest::redirect::Policy::custom(|attempt| {
        let origin = |url: &Url| url.origin().ascii_serialization();
        let to = origin(attempt.url());
        match attempt.previous().first().map(origin) {
            Some(from) if from != to => attempt.error(format!(
                "{from} redirects to {to}, which is not followed: it would \
                 be sent the credentials"
            )),
            _ if attempt.previous().len() > LIMIT => {
                attempt.error("too many redirects")
            }
            _ => attempt.follow(),
        }
    })
}

/// The message of `error`, with what was wrong with the request or stopped a
/// redirect, if that is what it is: [`reqwest`] leaves it out.
pub(crate) fn describe(error: &reqwest::Error) -> String {
    match std::error::Error::source(error) {
        Some(reason) if error.is_redirect() || error.is_builder() => {
            format!("{error}: {reason}")
        }
        _ => error.to_string(),
    }
}

/// Whether [`Client::send`] can send a request a second time.
#[cfg(feature = "client")]
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Repeat {
    /// Once more: a repeat does nothing that lasts.
    Once,
    /// Never: it creates something or acts on something, or could.
    Never,
}

/// Marks a response that refused a token, to a request that was not repeated.
#[cfg(feature = "client")]
#[derive(Clone)]
struct NotRepeated;

/// The `response` if its status is OK, or the [`Error`] that it is.
#[cfg(feature = "client")]
pub(crate) async fn accepted(
    response: reqwest::Response,
) -> Result<reqwest::Response> {
    let status = response.status();
    if status == reqwest::StatusCode::OK {
        return Ok(response);
    }
    // Now: reading the body consumes the response, headers and all.
    let headers = response.headers().clone();
    let token_replaced = response.extensions().get::<NotRepeated>().is_some();
    let sent = sent(&response);
    let (mut body, cut) = text_that_came(response).await;
    // An error of the API's is left to be looked at field by field.
    if sent.is_in(&body) && body_error(&body).is_err() {
        body = Sent::QUOTED.into();
    }
    let mut error = error_response(status, &headers, &body);
    match &mut error {
        Error::Anthropic(error) => {
            error.leave_out(&sent);
            error.info_mut().token_replaced = token_replaced;
        }
        Error::NonJsonResponse { body, .. } => {
            if let Some(cut) = cut {
                body.push_str(&format!("... [cut off: {cut}]"));
            }
        }
        _ => {}
    }
    Err(error)
}

/// The body of a failed `response`, as much of it as came, and what cut it
/// off, if anything did: the status says more than that, and is not to be lost
/// for it.
#[cfg(feature = "client")]
async fn text_that_came(
    mut response: reqwest::Response,
) -> (String, Option<reqwest::Error>) {
    let mut bytes = Vec::new();
    let cut = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            Ok(None) => break None,
            // See `unnamed`.
            Err(error) => break Some(error.without_url()),
        }
    };
    #[cfg(feature = "log")]
    if let Some(cut) = &cut {
        log::warn!("The body of a failed response was cut off: {cut}");
    }
    (String::from_utf8_lossy(&bytes).into_owned(), cut)
}

/// `base` with `segments` added to its path, each one escaped, and no trailing
/// slash. An error for a segment that would not end up as one: `url` drops an
/// empty one, `.` and `..`, and strips line breaks and tabs.
#[cfg(feature = "client")]
pub(crate) fn under<'a, I>(base: &Url, segments: I) -> Result<Url>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut url = base.clone();
    let mut path = url
        .path_segments_mut()
        .expect("an endpoint's URL has a host");
    path.pop_if_empty();
    for segment in segments {
        if matches!(segment, "" | "." | "..")
            || segment.contains(char::is_control)
        {
            return Err(Error::InvalidInput {
                what: "id",
                value: segment.into(),
            });
        }
        path.push(segment);
    }
    drop(path);
    Ok(url)
}

/// `name`, if it can go in the header of a multipart form's part.
#[cfg(feature = "client")]
pub(crate) fn file_name(
    name: std::borrow::Cow<'static, str>,
) -> Result<std::borrow::Cow<'static, str>> {
    if name.contains(char::is_control) {
        return Err(Error::InvalidInput {
            what: "file name",
            value: name.into(),
        });
    }
    Ok(name)
}

/// `prompt` as JSON, with its `stream` set to this.
#[cfg(feature = "client")]
fn with_stream<P>(prompt: P, stream: bool) -> Result<serde_json::Value>
where
    P: Serialize,
{
    use serde_json::Value;

    let mut json = serde_json::to_value(prompt)?;
    let kind = match &mut json {
        Value::Object(fields) => {
            fields.insert("stream".into(), stream.into());
            return Ok(json);
        }
        Value::Array(_) => "an array",
        Value::String(_) => "a string",
        Value::Number(_) => "a number",
        Value::Bool(_) => "a boolean",
        Value::Null => "null",
    };
    Err(Error::InvalidInput {
        what: "prompt, which has to serialize to a JSON object",
        value: kind.into(),
    })
}

/// Whether a response says that it is JSON or a web page, which has no events
/// to find. Any other type, or none, is taken for a stream if one was asked
/// for: not every server names it right.
#[cfg(feature = "client")]
fn is_no_stream(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok()?.split(';').next())
        .is_some_and(|kind| {
            ["application/json", "text/html"]
                .iter()
                .any(|no| kind.trim().eq_ignore_ascii_case(no))
        })
}

/// The credential that `response` is the answer to.
#[cfg(feature = "client")]
fn sent(response: &reqwest::Response) -> Sent {
    let sent = response.extensions().get::<Sent>();
    sent.cloned().unwrap_or_default()
}

/// The [`Meta`](response::Meta) in `headers`, but for what quotes the
/// credential.
#[cfg(feature = "client")]
fn response_meta(
    headers: &reqwest::header::HeaderMap,
    sent: &Sent,
) -> response::Meta {
    let mut meta = response::Meta::from(headers);
    meta.leave_out(sent);
    meta
}

/// The [`Error`] of a `body` that is not what it should be. That of
/// [`serde_json`] quotes the string it did not expect.
#[cfg(feature = "client")]
fn parse_error(error: serde_json::Error, body: &str, sent: &Sent) -> Error {
    if sent.is_in(body) {
        return Error::Parse(serde::de::Error::custom(Sent::QUOTED));
    }
    error.into()
}

/// `error`, unless it names a host, to redirect to, that quotes the
/// credential.
#[cfg(feature = "client")]
fn unquoted(error: reqwest::Error, sent: &Sent) -> Error {
    if sent.is_in(&describe(&error)) {
        return Error::UnexpectedResponse {
            message: "a redirect that quotes the credential",
        };
    }
    error.into()
}

/// `error`, for a body that could not be read, without the URL that
/// [`reqwest`] names in it: that of a redirect could quote the credential.
#[cfg(feature = "client")]
pub(crate) fn unnamed(error: reqwest::Error) -> Error {
    error.without_url().into()
}

/// The text of a response.
#[cfg(feature = "client")]
#[derive(derive_more::Deref)]
pub(crate) struct Body {
    #[deref]
    text: String,
    sent: Sent,
}

#[cfg(feature = "client")]
impl Body {
    /// Read a `response`, whatever its status.
    async fn read(response: reqwest::Response) -> Result<Self> {
        let sent = sent(&response);
        let text = response.text().await.map_err(unnamed)?;
        Ok(Self { text, sent })
    }
}

/// The body of an [`accepted`] `response`.
#[cfg(feature = "client")]
pub(crate) async fn ok_body(response: reqwest::Response) -> Result<Body> {
    let body = Body::read(accepted(response).await?).await?;

    #[cfg(feature = "log")]
    {
        log::debug!("RECV:{}", body.sent.logged(&body));
    }

    Ok(body)
}

/// Read `response` body as text and parse it as JSON, logging the raw
/// body (truncated to [`NON_JSON_BODY_SNIPPET_LEN`]) at `error!` level
/// on parse failure.
///
/// Use this instead of `response.json().await?` on any post-OK-status
/// body where the caller needs structured output. The built-in
/// [`reqwest::Response::json`] path surfaces only the opaque
/// `"error decoding response body"` message and discards the bytes
/// before they can be logged, leaving upstream schema drift or edge-
/// proxy error bodies undiagnosable without a packet capture.
///
/// `context` identifies the call site in the log message (for
/// example, `"batch::Metadata"` or `"TokenCount"`). It is unused when
/// the `log` feature is disabled.
#[cfg(feature = "client")]
async fn parse_body<T>(response: reqwest::Response, context: &str) -> Result<T>
where
    T: serde::de::DeserializeOwned,
{
    parse_json(&Body::read(response).await?, context)
}

/// Parse a response `body` as JSON; the half of [`parse_body`] for one that
/// is already read.
#[cfg(feature = "client")]
pub(crate) fn parse_json<T>(
    body: &Body,
    #[cfg_attr(not(feature = "log"), allow(unused_variables))] context: &str,
) -> Result<T>
where
    T: serde::de::DeserializeOwned,
{
    match serde_json::from_str::<T>(body) {
        Ok(value) => Ok(value),
        Err(e) => {
            #[cfg(feature = "log")]
            {
                log::error!(
                    "ERROR:Could not parse {} from JSON: {}",
                    context,
                    truncate_body(&body.sent.logged(body)),
                );
            }
            Err(parse_error(e, body, &body.sent))
        }
    }
}

/// The [`AnthropicError`] in the body of a response, if it is one.
#[cfg(feature = "client")]
pub(crate) fn body_error(body: &str) -> serde_json::Result<AnthropicError> {
    let wrapper: AnthropicErrorWrapper = serde_json::from_str(body)?;
    Ok(wrapper.error.or_request_id(wrapper.request_id))
}

/// `id`, if it has the shape of a [request id] (which has 28 characters), and
/// so can be shown whoever sent it.
///
/// [request id]: <https://platform.claude.com/docs/en/api/errors#request-id>
#[cfg(feature = "client")]
pub(crate) fn as_request_id(id: &str) -> Option<&str> {
    let rest = id.strip_prefix("req_")?;
    let valid = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    ((1..=28).contains(&rest.len()) && rest.bytes().all(valid)).then_some(id)
}

/// The [`AnthropicError`] of a non-OK response, if its body is one, with what
/// the headers say (see [`ErrorInfo`]) and, for an unrecognized `type`, the
/// HTTP status (see [`AnthropicError::Unknown`]).
#[cfg(feature = "client")]
fn api_error(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    body: &str,
) -> serde_json::Result<AnthropicError> {
    let mut error = body_error(body)?;
    let info = error.info_mut();
    info.set_meta(headers.into());
    info.should_retry = parse_should_retry(headers);
    error.set_retry_after(parse_retry_after(headers));
    error.set_status(status.as_u16());
    Ok(error)
}

/// Build the [`Error`] for a non-OK response, shared by `Client::get` and
/// [`Client::post`]: an [`api_error`], or an [`Error::NonJsonResponse`].
#[cfg(feature = "client")]
fn error_response(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    body: &str,
) -> Error {
    match api_error(status, headers, body) {
        Ok(error) => error.into(),
        Err(_parse_err) => {
            // A proxy can quote the request, secrets and all.
            let body = redact(body);
            let body = truncate_body(&body).into_owned();
            #[cfg(feature = "log")]
            {
                log::error!(
                    "ERROR:non-JSON error body (status {}): {body}",
                    status.as_u16(),
                );
            }
            Error::NonJsonResponse {
                status: status.as_u16(),
                body,
                retry_after: parse_retry_after(headers),
            }
        }
    }
}

/// Mozilla's root certificates, as [`webpki_root_certs`] ships them, less the
/// [`CONSTRAINED_ROOTS`].
#[cfg(all(feature = "client", feature = "rustls-tls"))]
fn mozilla_roots() -> impl Iterator<Item = reqwest::Certificate> {
    static ROOTS: LazyLock<Vec<reqwest::Certificate>> = LazyLock::new(|| {
        webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .filter(|der| !is_constrained_root(der))
            .map(|der| reqwest::Certificate::from_der(der).expect("valid DER"))
            .collect()
    });

    ROOTS.iter().cloned()
}

/// Names of the roots Mozilla trusts only for some domains. That limit is
/// Mozilla's, not in the certificate, and [`reqwest::Certificate`] can't
/// carry it, so rather than trust them for every domain we don't trust them.
#[cfg(all(feature = "client", feature = "rustls-tls"))]
const CONSTRAINED_ROOTS: &[&str] = &[
    // Turkey's government CA: `.tr` only.
    "TUBITAK Kamu SM SSL Kok Sertifikasi - Surum 1",
];

/// Whether the certificate `der` is one of the [`CONSTRAINED_ROOTS`].
#[cfg(all(feature = "client", feature = "rustls-tls"))]
fn is_constrained_root(der: &[u8]) -> bool {
    CONSTRAINED_ROOTS
        .iter()
        .any(|name| der.windows(name.len()).any(|w| w == name.as_bytes()))
}

/// Parse the `x-should-retry` response header, `true` or `false`.
#[cfg(feature = "client")]
pub(crate) fn parse_should_retry(
    headers: &reqwest::header::HeaderMap,
) -> Option<bool> {
    headers.get("x-should-retry")?.to_str().ok()?.parse().ok()
}

/// Parse the `retry-after` response header as a whole number of seconds.
///
/// Anthropic sends seconds. The HTTP-date form of `retry-after` is legal per
/// the spec but Anthropic does not use it, so we treat anything that isn't a
/// plain integer as `None` rather than pulling in a date parser. Surfaced
/// through [`Error::retry_after`].
#[cfg(feature = "client")]
pub(crate) fn parse_retry_after(
    headers: &reqwest::header::HeaderMap,
) -> Option<u32> {
    headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        // More than a century is still "don't".
        .map(|secs| secs.try_into().unwrap_or(u32::MAX))
}

/// Truncate `body` to at most [`NON_JSON_BODY_SNIPPET_LEN`] bytes at a
/// valid UTF-8 boundary, appending a `... [N more bytes]` suffix if the
/// body was longer.
#[cfg(any(feature = "client", test))]
fn truncate_body(body: &str) -> std::borrow::Cow<'_, str> {
    if body.len() <= NON_JSON_BODY_SNIPPET_LEN {
        return std::borrow::Cow::Borrowed(body);
    }
    // Walk backward from the budget to find a valid UTF-8 boundary so we
    // don't slice through a multi-byte character.
    let mut cut = NON_JSON_BODY_SNIPPET_LEN;
    while cut > 0 && !body.is_char_boundary(cut) {
        cut -= 1;
    }
    let remaining = body.len() - cut;
    std::borrow::Cow::Owned(format!(
        "{}... [{remaining} more bytes]",
        &body[..cut]
    ))
}

/// [`Client`] error type.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// HTTP error.
    #[error("HTTP error: {}", describe(.0))]
    HTTP(#[from] reqwest::Error),
    /// Data could not be parsed.
    #[error("Parse error: {0}")]
    Parse(#[from] serde_json::Error),
    /// Anthropic error.
    #[error("Anthropic error: {0}")]
    Anthropic(#[from] AnthropicError),
    /// The server returned a non-OK status whose body could not be parsed
    /// as an [`AnthropicError`] — most commonly a proxy or edge layer
    /// (Cloudflare, gateway timeout) returning HTML or plaintext instead
    /// of the documented JSON error shape. The body is truncated to
    /// `NON_JSON_BODY_SNIPPET_LEN` bytes so the error fits in a log
    /// line, and says so at its end, as it does if the connection was lost
    /// before all of it came. The value of a JSON key that names a token is
    /// left out.
    #[error("non-JSON error response (status {status}): {body}")]
    #[allow(missing_docs)]
    NonJsonResponse {
        status: u16,
        body: String,
        /// Seconds to wait before retrying, from the `retry-after` header.
        /// See [`Self::retry_after`].
        retry_after: Option<u32>,
    },
    /// Unexpected response from the API. These should never happen unless the
    /// server is misbehaving (for example, returning a stream when a message is
    /// expected).
    #[error("Unexpected response: {message}")]
    #[allow(missing_docs)]
    UnexpectedResponse { message: &'static str },
    /// The request sets a parameter that the client's [`ApiVersion`]
    /// removed. It was not sent.
    #[error(transparent)]
    RemovedParameter(#[from] crate::version::RemovedParameter),
    /// The batch with this id has ended, but the API gives no URL for its
    /// results: polling again won't change that. They are only kept for 29
    /// days after the batch was created.
    #[error("batch `{id}` has ended, and its results are not available")]
    #[allow(missing_docs)]
    NoBatchResults { id: String },
    /// An id or a file name that can't be sent as one: an empty id, or `.` or
    /// `..`, would name another endpoint, and a line break would end the
    /// header a file name is in. Or a [thread]'s continuation to count, which
    /// is not the whole conversation, or a prompt that isn't a JSON object.
    /// Nothing was sent.
    ///
    /// [thread]: crate::prompt::Thread::Continue
    #[error("{value:?} is not a valid {what}")]
    #[allow(missing_docs)]
    InvalidInput { what: &'static str, value: String },
    /// A prompt's id in [`Client::tagged_batch`] can't be used. The batch was
    /// not sent. (The id of a batch itself, like that of a file, is an
    /// [`InvalidInput`](Self::InvalidInput).)
    #[cfg(feature = "batch")]
    #[error(transparent)]
    BatchId(#[from] batch::IdError),
    /// The response holds something this crate doesn't know, and the caller
    /// asked to refuse that with
    /// [`deny_unknown`](crate::response::Message::deny_unknown). Never from
    /// the client itself.
    #[error(transparent)]
    Unknown(#[from] crate::response::UnknownError),
    /// An access token, or any renewable [`Credential`], would have gone to
    /// this host over plain `http`. Nothing was sent: see
    /// [`Client::base_url`].
    #[cfg(feature = "client")]
    #[error(
        "refused to send an access token to {host} without https, as others \
         could read it on the way"
    )]
    #[allow(missing_docs)]
    InsecureUrl { host: String },
    /// The URL of this host has a user name or a password, which would go in
    /// the same header as the access token. Nothing was sent.
    #[cfg(feature = "client")]
    #[error(
        "refused to send an access token to {host} beside the user name or \
         password in its URL: both go in the `Authorization` header"
    )]
    #[allow(missing_docs)]
    UrlLogin { host: String },
    /// There is no [`Credential`] to send, as a new token could not be had.
    /// Requests that waited for the same one share the error. See
    /// [`credential::Error::is_retryable`].
    #[cfg(feature = "client")]
    #[error("Credential error: {0}")]
    Credential(#[from] Arc<credential::Error>),
    /// The API refused (`401`) an access token that should still have been
    /// good, in the request with this id, and a new one could not be had. The
    /// token may have been revoked, or something on the way answers for the
    /// API.
    #[cfg(feature = "client")]
    #[error(
        "the API refused the access token{}, and there is no new one: {error}",
        credential::request(.request_id.as_deref())
    )]
    #[allow(missing_docs)]
    TokenRefused {
        request_id: Option<String>,
        #[source]
        error: Arc<credential::Error>,
    },
}

/// Whether the docs have a request with this status sent again. See
/// [Retries](https://platform.claude.com/docs/en/api/errors#retries).
pub(crate) fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 429 | 500..)
}

/// Whether a request that got no answer may get one if it is sent again.
pub(crate) fn is_retryable_failure(error: &reqwest::Error) -> bool {
    // It would be redirected again.
    if error.is_redirect() {
        return false;
    }
    // `is_request` is a send that failed, as when the connection is reset; one
    // that couldn't be built is not among them.
    #[cfg(not(target_arch = "wasm32"))]
    let connect = error.is_connect();
    #[cfg(target_arch = "wasm32")]
    let connect = false;
    let status = error.status().map(|status| status.as_u16());
    connect
        || error.is_timeout()
        || error.is_request()
        || status.is_some_and(is_retryable_status)
}

impl Error {
    /// Whether sending the same request again may work: after a failed
    /// connection or a timeout, for a response by its status, and for an error
    /// of the API's as [`AnthropicError::is_retryable`] says. Without an access
    /// token, it is as `credential::Error::is_retryable` says. Not for one that
    /// was refused here, redirected to another host, or answered with
    /// something that can't be read.
    ///
    /// ```no_run
    /// # #[cfg(feature = "client")]
    /// # async fn ask(
    /// #     client: misanthropic::Client,
    /// #     prompt: misanthropic::Prompt,
    /// # ) -> misanthropic::client::Result<()> {
    /// let mut tries = 0;
    /// let reply = loop {
    ///     match client.message(&prompt).await {
    ///         Err(error) if error.is_retryable() && tries < 3 => tries += 1,
    ///         reply => break reply?,
    ///     }
    ///     // Wait here: `Error::retry_after`, or longer each time.
    /// };
    /// # Ok(())
    /// # }
    /// ```
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Anthropic(error) => error.is_retryable(),
            Self::NonJsonResponse { status, .. } => {
                is_retryable_status(*status)
            }
            Self::HTTP(error) => is_retryable_failure(error),
            // Exhaustive on purpose: a new kind must be classified.
            Self::Parse(_)
            | Self::UnexpectedResponse { .. }
            | Self::RemovedParameter(_)
            | Self::NoBatchResults { .. }
            | Self::InvalidInput { .. }
            | Self::Unknown(_) => false,
            #[cfg(feature = "batch")]
            Self::BatchId(_) => false,
            #[cfg(feature = "client")]
            Self::Credential(error) | Self::TokenRefused { error, .. } => {
                error.is_retryable()
            }
            #[cfg(feature = "client")]
            Self::InsecureUrl { .. } | Self::UrlLogin { .. } => false,
        }
    }

    /// How long the server asks to wait before the request is sent again, in
    /// the `retry-after` header of any failed response, the API's or not. For
    /// whether to send it at all, see [`Self::is_retryable`].
    pub fn retry_after(&self) -> Option<std::time::Duration> {
        match self {
            Self::Anthropic(error) => error.retry_after(),
            Self::NonJsonResponse { retry_after, .. } => {
                retry_after.map(seconds)
            }
            #[cfg(feature = "client")]
            Self::Credential(error) | Self::TokenRefused { error, .. } => {
                error.retry_after()
            }
            _ => None,
        }
    }

    /// Whether a message thread was lost and the full conversation should be
    /// replayed. See [`AnthropicError::thread_lost`].
    pub fn thread_lost(&self) -> bool {
        matches!(self, Self::Anthropic(error) if error.thread_lost())
    }
}

fn seconds(seconds: u32) -> std::time::Duration {
    std::time::Duration::from_secs(seconds.into())
}

/// The serialized shape of an [`Error`], tagged by `type`. The wrapped
/// `reqwest` and `serde_json` errors aren't `Serialize`, so they ride as their
/// message.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ErrorRepr<'a> {
    Http {
        message: String,
    },
    Parse {
        message: String,
    },
    Anthropic {
        message: String,
        error: &'a AnthropicError,
    },
    NonJsonResponse {
        status: u16,
        body: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_after: Option<u32>,
    },
    UnexpectedResponse {
        message: &'static str,
    },
    RemovedParameter {
        message: String,
        parameter: &'static str,
        version: &'static str,
    },
    NoBatchResults {
        message: String,
        id: &'a str,
    },
    InvalidInput {
        message: String,
        what: &'static str,
        value: &'a str,
    },
    #[cfg(feature = "batch")]
    BatchId {
        message: String,
    },
    Unknown {
        message: String,
        error: &'a crate::response::UnknownError,
    },
    #[cfg(feature = "client")]
    Credential {
        message: String,
    },
    #[cfg(feature = "client")]
    TokenRefused {
        message: String,
        request_id: Option<&'a str>,
    },
    #[cfg(feature = "client")]
    InsecureUrl {
        message: String,
        host: &'a str,
    },
    #[cfg(feature = "client")]
    UrlLogin {
        message: String,
        host: &'a str,
    },
}

impl Serialize for Error {
    fn serialize<S>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::HTTP(e) => ErrorRepr::Http {
                message: describe(e),
            },
            Self::Parse(e) => ErrorRepr::Parse {
                message: e.to_string(),
            },
            Self::Anthropic(error) => ErrorRepr::Anthropic {
                message: error.to_string(),
                error,
            },
            Self::NonJsonResponse {
                status,
                body,
                retry_after,
            } => ErrorRepr::NonJsonResponse {
                status: *status,
                body,
                retry_after: *retry_after,
            },
            Self::UnexpectedResponse { message } => {
                ErrorRepr::UnexpectedResponse { message }
            }
            Self::RemovedParameter(removed) => ErrorRepr::RemovedParameter {
                message: removed.to_string(),
                parameter: removed.parameter,
                version: removed.version.as_str(),
            },
            Self::NoBatchResults { id } => ErrorRepr::NoBatchResults {
                message: self.to_string(),
                id,
            },
            Self::InvalidInput { what, value } => ErrorRepr::InvalidInput {
                message: self.to_string(),
                what,
                value,
            },
            #[cfg(feature = "batch")]
            Self::BatchId(error) => ErrorRepr::BatchId {
                message: error.to_string(),
            },
            Self::Unknown(error) => ErrorRepr::Unknown {
                message: self.to_string(),
                error,
            },
            #[cfg(feature = "client")]
            Self::Credential(error) => ErrorRepr::Credential {
                message: error.to_string(),
            },
            #[cfg(feature = "client")]
            Self::TokenRefused { request_id, .. } => ErrorRepr::TokenRefused {
                message: self.to_string(),
                request_id: request_id.as_deref(),
            },
            #[cfg(feature = "client")]
            Self::InsecureUrl { host } => ErrorRepr::InsecureUrl {
                message: self.to_string(),
                host,
            },
            #[cfg(feature = "client")]
            Self::UrlLogin { host } => ErrorRepr::UrlLogin {
                message: self.to_string(),
                host,
            },
        }
        .serialize(serializer)
    }
}

/// Anthropic error type: the `error` object of an [error response], with the
/// request it belongs to.
///
/// The variant follows the body's `type`. One this crate doesn't know is an
/// [`Unknown`](Self::Unknown) that keeps it, so a new kind of error still
/// parses. Whatever the variant, [`request_id`](Self::request_id) and
/// [`error_code`](Self::error_code) say more.
///
/// [error response]: <https://platform.claude.com/docs/en/api/errors#error-shapes>
#[derive(Debug, thiserror::Error, PartialEq)]
#[allow(missing_docs)]
// Test-only: `skill_docs::tests` checks each variant is named in the skills.
#[cfg_attr(test, derive(strum::VariantNames))]
#[non_exhaustive]
pub enum AnthropicError {
    #[error("invalid request{}: {message}", self.shown_status())]
    InvalidRequest {
        message: String,
        info: Box<ErrorInfo>,
    },
    #[error(
        "authentication{}: {message}{}",
        self.shown_status(),
        .info.note()
    )]
    Authentication {
        message: String,
        info: Box<ErrorInfo>,
    },
    #[error("billing{}: {message}", self.shown_status())]
    Billing {
        message: String,
        info: Box<ErrorInfo>,
    },
    #[error("permission{}: {message}", self.shown_status())]
    Permission {
        message: String,
        info: Box<ErrorInfo>,
    },
    #[error("not found{}: {message}", self.shown_status())]
    NotFound {
        message: String,
        info: Box<ErrorInfo>,
    },
    /// The request conflicts with the current state of a resource.
    #[error("conflict{}: {message}", self.shown_status())]
    Conflict {
        message: String,
        info: Box<ErrorInfo>,
    },
    #[error("request too large{}: {message}", self.shown_status())]
    RequestTooLarge {
        message: String,
        info: Box<ErrorInfo>,
    },
    #[error("rate limit{}: {message}", self.shown_status())]
    RateLimit {
        message: String,
        /// Seconds to wait before retrying, taken from the `retry-after`
        /// response header. `None` if the header was absent or not a
        /// plain integer. See [`Self::retry_after`] for a [`Duration`].
        ///
        /// [`Duration`]: std::time::Duration
        retry_after: Option<u32>,
        info: Box<ErrorInfo>,
    },
    #[error("api error{}: {message}", self.shown_status())]
    API {
        message: String,
        info: Box<ErrorInfo>,
    },
    #[error("overloaded{}: {message}", self.shown_status())]
    Overloaded {
        message: String,
        /// Seconds to wait before retrying, taken from the `retry-after`
        /// response header. `None` if the header was absent or not a
        /// plain integer. See [`Self::retry_after`] for a [`Duration`].
        ///
        /// [`Duration`]: std::time::Duration
        retry_after: Option<u32>,
        info: Box<ErrorInfo>,
    },
    #[error("timeout{}: {message}", self.shown_status())]
    Timeout {
        message: String,
        info: Box<ErrorInfo>,
    },
    /// Any error `type` not covered by the variants above — either an
    /// Anthropic error kind introduced after this crate was released, or a
    /// synthetic error constructed by the crate itself (e.g. batch results
    /// for cancelled/expired items).
    #[error(
        "unknown error{}: {}{message}",
        self.shown_status(),
        info.kind.as_ref().map(|k| format!("{k}: ")).unwrap_or_default(),
    )]
    Unknown {
        /// The HTTP status when the error arrived as a non-OK response.
        /// `None` when there was no status to take: a bare deserialize, or
        /// an SSE `error` event mid-stream (the HTTP status was already
        /// 200). Synthetic errors can pass `Some(code)` when they have a
        /// meaningful status to carry.
        code: Option<NonZeroU16>,
        message: String,
        info: Box<ErrorInfo>,
    },
}

/// What identifies an [`AnthropicError`] beyond its kind and message.
/// [`Default`] is empty, for an error built by hand.
///
/// Two are equal if all but the [`meta`](Self::meta) is, of which only the
/// request id is compared, and serialized: an error equals its round trip.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ErrorInfo {
    /// What the headers of the response say, as for a message
    /// ([`response::Message::meta`]): the [request id] (which the body gives
    /// too), and the rate limits that a `429` ran into. All but the id is
    /// empty for an error in a stream, whose response was a success (see
    /// [`Stream::meta`](crate::Stream::meta)), or in a batch.
    ///
    /// [request id]: <https://platform.claude.com/docs/en/api/errors#request-id>
    pub meta: response::Meta,
    /// Whether to [retry] the request, from the `x-should-retry` header:
    /// where the API says so, it goes over the status.
    ///
    /// [retry]: <https://platform.claude.com/docs/en/api/errors>
    pub should_retry: Option<bool>,
    /// Seconds to wait before retrying, from the `retry-after` header, for an
    /// error of a kind that has no field of its own for it.
    /// [`AnthropicError::retry_after`] is the one to read, whichever it is.
    pub retry_after: Option<u32>,
    /// The API refused a token of a renewable credential, and the next request
    /// gets a new one, but this one creates something, or calls MCP servers,
    /// and was not repeated.
    /// Repeat it yourself if that is safe: see
    /// `Client::from_credential`. Like the meta, it is not serialized or
    /// compared.
    pub token_replaced: bool,
    /// The body's `error.details`, if it has any.
    pub details: Option<ErrorDetails>,
    /// The HTTP status of the response, where it isn't the one the error's
    /// kind usually has: an `invalid_request_error` can be more than a 400.
    /// [`AnthropicError::status`] is the one to read, whichever it is. (An
    /// [`Unknown`](AnthropicError::Unknown) error has it in its `code`.)
    pub status: Option<NonZeroU16>,
    /// The `type` of an [`Unknown`](AnthropicError::Unknown) error, which
    /// [`AnthropicError::kind`] gives. `None` for a synthetic one.
    kind: Option<Cow<'static, str>>,
}

impl ErrorInfo {
    /// Set the [`meta`](Self::meta) to the response's. The body's own request
    /// id wins.
    #[cfg(feature = "client")]
    fn set_meta(&mut self, meta: response::Meta) {
        let request_id = self.meta.request_id.take();
        self.meta = meta;
        self.meta.request_id = request_id.or(self.meta.request_id.take());
    }

    /// What [`Self::token_replaced`] means, for the end of a message.
    fn note(&self) -> &'static str {
        if self.token_replaced {
            " (the next request gets a new access token; this one was not \
             sent again, as what it does could be done twice)"
        } else {
            ""
        }
    }
}

impl PartialEq for ErrorInfo {
    fn eq(&self, other: &Self) -> bool {
        // Every field by name: a new one must be classified here.
        let Self {
            meta,
            should_retry,
            retry_after,
            token_replaced: _,
            details,
            status,
            kind,
        } = self;
        meta.request_id == other.meta.request_id
            && *should_retry == other.should_retry
            && *retry_after == other.retry_after
            && *details == other.details
            && *status == other.status
            && *kind == other.kind
    }
}

/// The `details` of an [`AnthropicError`]: an [error code] that names one
/// cause among the several its kind can have, and what that code comes with.
///
/// [error code]: <https://platform.claude.com/docs/en/api/errors#error-codes>
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ErrorDetails {
    /// Which cause it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<ErrorCode>,
    /// The code's other fields, e.g. the `paths` of the blocks at fault.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

impl ErrorDetails {
    /// Details of just an [`error_code`](Self::error_code).
    pub fn new(error_code: impl Into<ErrorCode>) -> Self {
        Self {
            error_code: Some(error_code.into()),
            other: Default::default(),
        }
    }
}

impl AnthropicError {
    /// The error of the wire `kind` (its `type`, e.g. `not_found_error`): a
    /// known kind's variant, else [`Unknown`](Self::Unknown).
    pub fn new(
        kind: impl Into<Cow<'static, str>>,
        message: impl Into<String>,
    ) -> Self {
        AnthropicErrorWire {
            kind: kind.into(),
            message: message.into(),
            retry_after: None,
            code: None,
            details: None,
            request_id: None,
            should_retry: None,
        }
        .into()
    }

    /// The error's `type` on the wire, e.g. `rate_limit_error`.
    pub fn kind(&self) -> &str {
        match self {
            Self::InvalidRequest { .. } => "invalid_request_error",
            Self::Authentication { .. } => "authentication_error",
            Self::Billing { .. } => "billing_error",
            Self::Permission { .. } => "permission_error",
            Self::NotFound { .. } => "not_found_error",
            Self::Conflict { .. } => "conflict_error",
            // This inconsistency is in the API.
            Self::RequestTooLarge { .. } => "request_too_large",
            Self::RateLimit { .. } => "rate_limit_error",
            Self::API { .. } => "api_error",
            Self::Overloaded { .. } => "overloaded_error",
            Self::Timeout { .. } => "timeout_error",
            Self::Unknown { info, .. } => {
                info.kind.as_deref().unwrap_or("unknown")
            }
        }
    }

    /// The human-readable message. Its wording can change, so match on the
    /// variant or the [`error_code`](Self::error_code).
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidRequest { message, .. }
            | Self::Authentication { message, .. }
            | Self::Billing { message, .. }
            | Self::Permission { message, .. }
            | Self::NotFound { message, .. }
            | Self::Conflict { message, .. }
            | Self::RequestTooLarge { message, .. }
            | Self::RateLimit { message, .. }
            | Self::API { message, .. }
            | Self::Overloaded { message, .. }
            | Self::Timeout { message, .. }
            | Self::Unknown { message, .. } => message,
        }
    }

    /// The [`ErrorInfo`] every variant carries.
    pub fn info(&self) -> &ErrorInfo {
        match self {
            Self::InvalidRequest { info, .. }
            | Self::Authentication { info, .. }
            | Self::Billing { info, .. }
            | Self::Permission { info, .. }
            | Self::NotFound { info, .. }
            | Self::Conflict { info, .. }
            | Self::RequestTooLarge { info, .. }
            | Self::RateLimit { info, .. }
            | Self::API { info, .. }
            | Self::Overloaded { info, .. }
            | Self::Timeout { info, .. }
            | Self::Unknown { info, .. } => info,
        }
    }

    /// [`Self::info`], mutably.
    pub fn info_mut(&mut self) -> &mut ErrorInfo {
        match self {
            Self::InvalidRequest { info, .. }
            | Self::Authentication { info, .. }
            | Self::Billing { info, .. }
            | Self::Permission { info, .. }
            | Self::NotFound { info, .. }
            | Self::Conflict { info, .. }
            | Self::RequestTooLarge { info, .. }
            | Self::RateLimit { info, .. }
            | Self::API { info, .. }
            | Self::Overloaded { info, .. }
            | Self::Timeout { info, .. }
            | Self::Unknown { info, .. } => info,
        }
    }

    /// Leave out every text in it that quotes the credential.
    pub(crate) fn leave_out(&mut self, sent: &Sent) {
        let quoted = || Cow::Borrowed(Sent::QUOTED);
        if sent.is_in(self.message()) {
            *self.message_mut() = Sent::QUOTED.into();
        }
        let info = self.info_mut();
        info.meta.leave_out(sent);
        if info.kind.as_ref().is_some_and(|kind| sent.is_in(kind)) {
            info.kind = Some(quoted());
        }
        // Whatever is in it, at any depth.
        let details = serde_json::to_string(&info.details);
        if details.is_ok_and(|details| sent.is_in(&details)) {
            info.details = Some(ErrorDetails::new(quoted()));
        }
    }

    fn message_mut(&mut self) -> &mut String {
        match self {
            Self::InvalidRequest { message, .. }
            | Self::Authentication { message, .. }
            | Self::Billing { message, .. }
            | Self::Permission { message, .. }
            | Self::NotFound { message, .. }
            | Self::Conflict { message, .. }
            | Self::RequestTooLarge { message, .. }
            | Self::RateLimit { message, .. }
            | Self::API { message, .. }
            | Self::Overloaded { message, .. }
            | Self::Timeout { message, .. }
            | Self::Unknown { message, .. } => message,
        }
    }

    /// The [`Meta`](response::Meta)data of the response: see
    /// [`ErrorInfo::meta`].
    pub fn meta(&self) -> &response::Meta {
        &self.info().meta
    }

    /// The id of the request, to quote to Anthropic's support.
    pub fn request_id(&self) -> Option<&str> {
        self.meta().request_id.as_deref()
    }

    /// Whether the API says to retry: see [`ErrorInfo::should_retry`].
    pub fn should_retry(&self) -> Option<bool> {
        self.info().should_retry
    }

    /// The [`ErrorDetails::error_code`], which names one cause of an error,
    /// e.g. [`EnforcedSpendLimitReached`] for a [`RateLimit`] that waiting
    /// won't lift.
    ///
    /// [`EnforcedSpendLimitReached`]: ErrorCode::EnforcedSpendLimitReached
    /// [`RateLimit`]: Self::RateLimit
    pub fn error_code(&self) -> Option<&ErrorCode> {
        self.info().details.as_ref()?.error_code.as_ref()
    }

    /// The HTTP status of the error: the response's own, or, for an error
    /// that came without one (in a stream or a batch), the one its kind
    /// usually has.
    pub fn status(&self) -> Option<NonZeroU16> {
        self.info().status.or_else(|| self.usual_status())
    }

    /// The [`status`](Self::status) for after the kind in a message, if there
    /// is one.
    fn shown_status(&self) -> String {
        self.status()
            .map_or_else(String::new, |status| format!(" ({status})"))
    }

    /// The status the docs give this kind of error.
    fn usual_status(&self) -> Option<NonZeroU16> {
        let status = match self {
            Self::InvalidRequest { .. } => 400,
            Self::Authentication { .. } => 401,
            Self::Permission { .. } => 403,
            Self::NotFound { .. } => 404,
            Self::Conflict { .. } => 409,
            Self::RequestTooLarge { .. } => 413,
            Self::RateLimit { .. } => 429,
            Self::API { .. } => 500,
            Self::Overloaded { .. } => 529,
            Self::Unknown { code, .. } => return *code,
            // The docs' 402 is that of a response, which has its own.
            Self::Billing { .. } | Self::Timeout { .. } => return None,
        };
        NonZeroU16::new(status)
    }

    /// Suggested wait before retrying, parsed from the `retry-after`
    /// response header, which an error of any kind can have. `None` if the
    /// header was absent or not a plain integer.
    ///
    /// Only how long to wait: whether to retry at all is
    /// [`is_retryable`](Self::is_retryable)'s to say.
    pub fn retry_after(&self) -> Option<std::time::Duration> {
        self.retry_after_secs().map(seconds)
    }

    fn retry_after_secs(&self) -> Option<u32> {
        match self {
            Self::RateLimit { retry_after, .. }
            | Self::Overloaded { retry_after, .. } => *retry_after,
            _ => None,
        }
        .or(self.info().retry_after)
    }

    /// Whether sending the same request again may work: what the API [says]
    /// of this very response ([`should_retry`](Self::should_retry)), if it
    /// does; else by its [`error_code`](Self::error_code), if the docs say so
    /// of that (see [`ErrorCode::is_retryable`]); else by its
    /// [`status`](Self::status): 408, 409, 429, or 500 and up. A timeout is
    /// too, whatever its status.
    ///
    /// Back off between tries, by [`retry_after`](Self::retry_after) if there
    /// is one, and limit them.
    ///
    /// [says]: <https://platform.claude.com/docs/en/api/errors#retries>
    pub fn is_retryable(&self) -> bool {
        self.should_retry()
            .or_else(|| self.error_code()?.is_retryable())
            .unwrap_or_else(|| {
                matches!(self, Self::Timeout { .. })
                    || self
                        .status()
                        .is_some_and(|s| is_retryable_status(s.get()))
            })
    }

    /// Whether the API could not continue a message thread and the full
    /// conversation should be sent again, as a new one:
    /// [`Prompt::on_thread`] with `None`. If the thread is lost again right
    /// after a replay, the API may be unable to store the conversation (see
    /// [Recover when a thread can't be continued]).
    ///
    /// [Recover when a thread can't be continued]: <https://platform.claude.com/docs/en/build-with-claude/message-threads#recover>
    pub fn thread_lost(&self) -> bool {
        matches!(
            self.error_code(),
            Some(
                ErrorCode::ThreadNotFound
                    | ErrorCode::ThreadAlreadyContinued
                    | ErrorCode::ThreadContinueInFlight
            )
        )
    }

    /// Set the `retry-after` hint (in seconds), where the variant keeps it:
    /// see [`ErrorInfo::retry_after`]. Used by the client to fold the response
    /// header into the parsed error body.
    #[cfg(feature = "client")]
    pub(crate) fn set_retry_after(&mut self, seconds: Option<u32>) {
        match self {
            Self::RateLimit { retry_after, .. }
            | Self::Overloaded { retry_after, .. } => *retry_after = seconds,
            _ => self.info_mut().retry_after = seconds,
        }
    }

    /// Set the [`status`](Self::status) to the response's, whatever the body
    /// calls its `code`, and [`Unknown`]'s `code` with it.
    ///
    /// [`Unknown`]: Self::Unknown
    #[cfg(feature = "client")]
    pub(crate) fn set_status(&mut self, status: u16) {
        let status = NonZeroU16::new(status);
        match self {
            Self::Unknown { code, .. } => *code = status,
            _ => {
                let usual = self.usual_status();
                self.info_mut().status = status.filter(|_| status != usual);
            }
        }
    }

    /// Set the [`request_id`](Self::request_id) unless there is one: it
    /// travels beside the `error` object, not in it.
    pub(crate) fn or_request_id(
        mut self,
        request_id: Option<Cow<'static, str>>,
    ) -> Self {
        let id = &mut self.info_mut().meta.request_id;
        *id = id.take().or(request_id);
        self
    }
}

/// The JSON of an [`AnthropicError`]: the wire's `error` object, plus what we
/// learn outside it (`retry_after`, `should_retry`, `code`, `request_id`). One
/// shape for every variant, both ways, so any `type` parses and none is lost.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "AnthropicError"))]
pub(crate) struct AnthropicErrorWire {
    /// The error kind, e.g. `invalid_request_error`, `rate_limit_error`,
    /// `overloaded_error`. Unrecognized kinds are accepted.
    #[serde(rename = "type")]
    kind: Cow<'static, str>,
    /// A human-readable description of the error.
    #[serde(default, deserialize_with = "lenient")]
    message: String,
    /// Seconds to wait before retrying, from the `retry-after` header.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    retry_after: Option<u32>,
    /// The HTTP status, when known: of an error of unrecognized kind, or one
    /// that its kind doesn't usually have.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    code: Option<NonZeroU16>,
    /// The error code and what it comes with.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    details: Option<ErrorDetails>,
    /// The id of the request that failed.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) request_id: Option<Cow<'static, str>>,
    /// Whether the API says to retry, from the `x-should-retry` header.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    should_retry: Option<bool>,
}

/// A value of the wrong type is as good as none: an error whose extras a
/// proxy or a compatible server shaped differently is still that error.
fn lenient<'de, T, D>(deserializer: D) -> std::result::Result<T, D::Error>
where
    T: Default + serde::de::DeserializeOwned,
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

impl From<AnthropicErrorWire> for AnthropicError {
    fn from(wire: AnthropicErrorWire) -> Self {
        let AnthropicErrorWire {
            kind,
            message,
            retry_after,
            code,
            details,
            request_id,
            should_retry,
        } = wire;
        // `code` is our field: another server may keep an error number of its
        // own there.
        let code = code.filter(|c| (100..600).contains(&c.get()));
        let mut info = Box::new(ErrorInfo {
            meta: response::Meta {
                request_id,
                ..Default::default()
            },
            should_retry,
            // Unless the variant has a field for it.
            retry_after: match kind.as_ref() {
                "rate_limit_error" | "overloaded_error" => None,
                _ => retry_after,
            },
            token_replaced: false,
            details,
            status: None,
            kind: None,
        });
        let mut error = match kind.as_ref() {
            "invalid_request_error" => Self::InvalidRequest { message, info },
            "authentication_error" => Self::Authentication { message, info },
            "billing_error" => Self::Billing { message, info },
            "permission_error" => Self::Permission { message, info },
            "not_found_error" => Self::NotFound { message, info },
            "conflict_error" => Self::Conflict { message, info },
            "request_too_large" => Self::RequestTooLarge { message, info },
            "rate_limit_error" => Self::RateLimit {
                message,
                retry_after,
                info,
            },
            "api_error" => Self::API { message, info },
            "overloaded_error" => Self::Overloaded {
                message,
                retry_after,
                info,
            },
            "timeout_error" => Self::Timeout { message, info },
            _ => {
                // A synthetic error has no kind of its own, and writes this.
                info.kind = (kind != "unknown").then_some(kind);
                return Self::Unknown {
                    code,
                    message,
                    info,
                };
            }
        };
        let usual = error.usual_status();
        error.info_mut().status = code.filter(|_| code != usual);
        error
    }
}

impl<'de> Deserialize<'de> for AnthropicError {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        AnthropicErrorWire::deserialize(deserializer).map(Self::from)
    }
}

impl From<&AnthropicError> for AnthropicErrorWire {
    fn from(error: &AnthropicError) -> Self {
        let code = match error {
            AnthropicError::Unknown { code, .. } => *code,
            _ => error.info().status,
        };
        let info = error.info();
        Self {
            kind: error.kind().to_string().into(),
            message: error.message().to_string(),
            retry_after: error.retry_after_secs(),
            code,
            details: info.details.clone(),
            request_id: info.meta.request_id.clone(),
            should_retry: info.should_retry,
        }
    }
}

impl Serialize for AnthropicError {
    fn serialize<S>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        AnthropicErrorWire::from(self).serialize(serializer)
    }
}

#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for AnthropicError {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        AnthropicErrorWire::schema_name()
    }

    fn json_schema(
        generator: &mut schemars::SchemaGenerator,
    ) -> schemars::Schema {
        generator.subschema_for::<AnthropicErrorWire>()
    }
}

// This is because the API tags errors and there isn't a way to tag
// both fields with "type" *and* the enum itself so we must wrap it.
#[derive(Deserialize)]
#[serde(tag = "error")]
#[cfg(feature = "client")]
pub(crate) struct AnthropicErrorWrapper {
    pub(crate) error: AnthropicError,
    #[serde(default, deserialize_with = "lenient")]
    pub(crate) request_id: Option<Cow<'static, str>>,
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use futures::TryStreamExt;

    use super::*;

    #[cfg(feature = "client")]
    #[test]
    fn test_betas_accumulate() {
        let client = Client::new("x".repeat(108)).unwrap();
        // Off by default — no header is sent.
        assert!(client.betas.is_empty());
        assert_eq!(beta::header(&client.betas), None);

        let one = client.beta(Beta::InterleavedThinking);
        assert_eq!(
            beta::header(&one.betas).as_deref(),
            Some("interleaved-thinking-2025-05-14")
        );

        // A second flag adds to the first; a repeat and a comma-separated
        // list change nothing but what they name. The clone it was built
        // from keeps its own set.
        let more = one
            .clone()
            .beta("b-2026-01-01, a-2026-01-01")
            .beta("interleaved-thinking-2025-05-14")
            .betas(["a-2026-01-01"]);
        assert_eq!(
            beta::header(&more.betas).as_deref(),
            Some("a-2026-01-01,b-2026-01-01,interleaved-thinking-2025-05-14")
        );
        assert_eq!(one.betas.len(), 1);
    }

    // Test body truncation for NonJsonResponse payloads.

    #[test]
    fn test_truncate_body_shorter_than_limit_is_borrowed() {
        let body = "short response";
        let out = truncate_body(body);
        assert_eq!(out.as_ref(), body);
        assert!(matches!(out, std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn test_truncate_body_exact_limit_is_borrowed() {
        let body = "a".repeat(NON_JSON_BODY_SNIPPET_LEN);
        let out = truncate_body(&body);
        assert_eq!(out.len(), NON_JSON_BODY_SNIPPET_LEN);
        assert!(matches!(out, std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn test_truncate_body_over_limit_is_owned_with_suffix() {
        let body = "a".repeat(NON_JSON_BODY_SNIPPET_LEN + 500);
        let out = truncate_body(&body);
        assert!(matches!(out, std::borrow::Cow::Owned(_)));
        assert!(out.starts_with(&"a".repeat(NON_JSON_BODY_SNIPPET_LEN)));
        assert!(out.ends_with("[500 more bytes]"));
    }

    #[test]
    fn test_truncate_body_does_not_split_utf8() {
        // Build a body where a multi-byte character straddles the limit.
        // Each `é` is 2 bytes. Pad with 2046 ASCII then add `é` so the
        // boundary falls inside the `é`.
        let mut body = "a".repeat(NON_JSON_BODY_SNIPPET_LEN - 1);
        body.push('é');
        body.push('é');
        let out = truncate_body(&body);
        // The truncate walks backward from 2048; the char at byte 2047
        // starts at 2047 and ends at 2049, so the walk lands at 2047.
        // Result must still be valid UTF-8.
        assert!(matches!(out, std::borrow::Cow::Owned(_)));
        // If this panics, we sliced through a multi-byte char.
        let _: &str = out.as_ref();
    }

    #[test]
    fn test_non_json_response_error_serializes() {
        let err = Error::NonJsonResponse {
            status: 502,
            body: "<html>502 Bad Gateway</html>".to_string(),
            retry_after: None,
        };
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["type"], "non_json_response");
        assert_eq!(json["status"], 502);
        assert_eq!(json["body"], "<html>502 Bad Gateway</html>");
    }

    /// The serialized shapes, pinned to literal JSON so a change to them is
    /// a deliberate edit here.
    #[tokio::test]
    async fn test_error_serializes_to_tagged_shapes() {
        let shape = |err: &Error| serde_json::to_value(err).unwrap();
        let literal = |json: &str| {
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        };

        let parse = serde_json::from_str::<u8>("x").unwrap_err();
        // The wrapped error's own message, not the outer `Display`.
        let message = parse.to_string();
        assert_eq!(
            shape(&parse.into()),
            literal(&format!(r#"{{"type":"parse","message":"{message}"}}"#))
        );

        let anthropic: Error = AnthropicError::NotFound {
            message: "no".into(),
            info: Default::default(),
        }
        .into();
        assert_eq!(
            shape(&anthropic),
            literal(
                r#"{"type":"anthropic","message":"not found (404): no",
                    "error":{"type":"not_found_error","message":"no"}}"#
            )
        );

        let unexpected = Error::UnexpectedResponse { message: "odd" };
        assert_eq!(
            shape(&unexpected),
            literal(r#"{"type":"unexpected_response","message":"odd"}"#)
        );

        let gone = Error::NoBatchResults { id: "b".into() };
        assert_eq!(
            shape(&gone),
            literal(
                r#"{"type":"no_batch_results","id":"b","message":
                    "batch `b` has ended, and its results are not available"}"#
            )
        );

        // Nothing listens on port 1: a connection error.
        let http = reqwest::Client::builder();
        #[cfg(feature = "rustls-tls")]
        let http = http.tls_certs_only([]);
        let http = http.build().unwrap();
        let reqwest = http.get("http://127.0.0.1:1").send().await.unwrap_err();
        let message = reqwest.to_string();
        let value = shape(&reqwest.into());
        assert_eq!(value["type"], "http");
        assert_eq!(value["message"], message);
    }

    /// We trust Mozilla's roots less exactly those it constrains, which
    /// `webpki-roots` records and `reqwest` can't express. A newly
    /// constrained root fails here: add it to `CONSTRAINED_ROOTS`.
    #[cfg(all(feature = "client", feature = "rustls-tls"))]
    #[test]
    fn roots_mozilla_constrains_are_not_trusted() {
        use webpki_root_certs::TLS_SERVER_ROOT_CERTS as CERTS;
        use webpki_roots::TLS_SERVER_ROOTS as ANCHORS;

        fn contains(der: &[u8], part: &[u8]) -> bool {
            der.windows(part.len()).any(|window| window == part)
        }

        // Same roots in both, or the constraints read below may be stale.
        assert_eq!(CERTS.len(), ANCHORS.len(), "crate versions differ");

        let mut constrained = 0;
        for cert in CERTS {
            let anchor = ANCHORS
                .iter()
                .find(|a| {
                    contains(cert, &a.subject)
                        && contains(cert, &a.subject_public_key_info)
                })
                .expect("the root is in both crates");

            assert_eq!(
                is_constrained_root(cert),
                anchor.name_constraints.is_some(),
                "{}",
                String::from_utf8_lossy(&anchor.subject),
            );
            constrained += usize::from(anchor.name_constraints.is_some());
        }

        // Each listed name is a root, so the list can't go stale either.
        assert_eq!(constrained, CONSTRAINED_ROOTS.len());
        assert_eq!(mozilla_roots().count(), CERTS.len() - constrained);
    }

    #[test]
    fn test_non_json_response_error_display() {
        let err = Error::NonJsonResponse {
            status: 502,
            body: "<html>oops</html>".to_string(),
            retry_after: None,
        };
        let msg = err.to_string();
        assert!(msg.contains("502"), "missing status: {msg}");
        assert!(msg.contains("<html>oops</html>"), "missing body: {msg}");
    }

    // Test error deserialization.

    #[test]
    fn test_anthropic_error_deserialize() {
        const INVALID_REQUEST: &str =
            r#"{"type":"invalid_request_error","message":"Invalid request"}"#;
        let error: AnthropicError =
            serde_json::from_str(INVALID_REQUEST).unwrap();
        assert_eq!(
            error,
            AnthropicError::InvalidRequest {
                message: "Invalid request".to_string(),
                info: Default::default()
            }
        );

        const AUTHENTICATION: &str = r#"{"type":"authentication_error","message":"Authentication error"}"#;
        let error: AnthropicError =
            serde_json::from_str(AUTHENTICATION).unwrap();
        assert_eq!(
            error,
            AnthropicError::Authentication {
                message: "Authentication error".to_string(),
                info: Default::default()
            }
        );

        const PERMISSION: &str =
            r#"{"type":"permission_error","message":"Permission denied"}"#;
        let error: AnthropicError = serde_json::from_str(PERMISSION).unwrap();
        assert_eq!(
            error,
            AnthropicError::Permission {
                message: "Permission denied".to_string(),
                info: Default::default()
            }
        );

        const NOT_FOUND: &str =
            r#"{"type":"not_found_error","message":"Resource not found"}"#;
        let error: AnthropicError = serde_json::from_str(NOT_FOUND).unwrap();
        assert_eq!(
            error,
            AnthropicError::NotFound {
                message: "Resource not found".to_string(),
                info: Default::default()
            }
        );

        const REQUEST_TOO_LARGE: &str =
            r#"{"type":"request_too_large","message":"Request too large"}"#;
        let error: AnthropicError =
            serde_json::from_str(REQUEST_TOO_LARGE).unwrap();
        assert_eq!(
            error,
            AnthropicError::RequestTooLarge {
                message: "Request too large".to_string(),
                info: Default::default()
            }
        );

        const RATE_LIMIT: &str =
            r#"{"type":"rate_limit_error","message":"Rate limit exceeded"}"#;
        let error: AnthropicError = serde_json::from_str(RATE_LIMIT).unwrap();
        assert_eq!(
            error,
            AnthropicError::RateLimit {
                message: "Rate limit exceeded".to_string(),
                retry_after: None,
                info: Default::default()
            }
        );

        const API: &str =
            r#"{"type":"api_error","message":"Internal server error"}"#;
        let error: AnthropicError = serde_json::from_str(API).unwrap();
        assert_eq!(
            error,
            AnthropicError::API {
                message: "Internal server error".to_string(),
                info: Default::default()
            }
        );

        const OVERLOADED: &str =
            r#"{"type":"overloaded_error","message":"Service overloaded"}"#;
        let error: AnthropicError = serde_json::from_str(OVERLOADED).unwrap();
        assert_eq!(
            error,
            AnthropicError::Overloaded {
                message: "Service overloaded".to_string(),
                retry_after: None,
                info: Default::default()
            }
        );

        // Test wrapped error (we use this in the client). We only need test one
        // variant because the wrapper is the same for all.
        #[cfg(feature = "client")]
        const INVALID_REQUEST_WRAPPED: &str = r#"{
  "type": "error",
  "error": {
    "type": "invalid_request_error",
    "message": "<string>"
  }
}"#;

        #[cfg(feature = "client")]
        {
            let error: AnthropicErrorWrapper =
                serde_json::from_str(INVALID_REQUEST_WRAPPED).unwrap();
            assert_eq!(
                error.error,
                AnthropicError::InvalidRequest {
                    message: "<string>".to_string(),
                    info: Default::default()
                }
            );
        }
    }

    // Test that unknown error types fall through to Unknown rather
    // than failing deserialization (the failure mode observed 2026-04-18
    // where reqwest surfaced an opaque "error decoding response body"
    // and the raw Anthropic response was gone).

    #[test]
    fn test_unknown_error_type_falls_through() {
        const UNKNOWN: &str = r#"{"type":"gateway_timeout_error","message":"upstream timed out"}"#;
        let error: AnthropicError = serde_json::from_str(UNKNOWN).unwrap();
        assert_eq!(
            error,
            AnthropicError::new("gateway_timeout_error", "upstream timed out")
        );
        // `status()` returns None for deserialize-fallback Unknowns —
        // we have no way to infer HTTP status from a type string alone.
        assert_eq!(error.status(), None);
    }

    #[test]
    fn test_unknown_error_type_without_message_field() {
        // Anthropic could (legally, by their own docs) ship an error
        // body missing the `message` field. Don't fail the whole
        // deserialize for that — default to empty string.
        const UNKNOWN: &str = r#"{"type":"brand_new_error"}"#;
        let error: AnthropicError = serde_json::from_str(UNKNOWN).unwrap();
        assert_eq!(error, AnthropicError::new("brand_new_error", ""));
    }

    #[test]
    fn test_anthropic_error_missing_type_field_is_rejected() {
        // But a body with no `type` at all is still a hard fail —
        // that's definitionally not an Anthropic error shape. The
        // outer `NonJsonResponse` / `parse_body` paths in
        // `client::post` / `client::get` will catch it and preserve
        // the raw body.
        const BAD: &str = r#"{"message":"where's my type?"}"#;
        assert!(serde_json::from_str::<AnthropicError>(BAD).is_err());
    }

    #[test]
    fn test_synthetic_unknown_preserves_code() {
        // Synthetic constructors (batch result for cancelled/expired,
        // stream assertion fallbacks) still supply a meaningful status
        // code via `Some(...)`. Confirm `status()` returns it.
        let e = AnthropicError::Unknown {
            code: Some(NonZeroU16::new(408).unwrap()),
            message: "Batch result expired".to_string(),
            info: Default::default(),
        };
        assert_eq!(e.status(), Some(NonZeroU16::new(408).unwrap()));
    }

    // Reactive retry-after handling (issue #33).

    #[test]
    fn test_retry_after_accessor() {
        use std::time::Duration;

        // A hint, as a Duration.
        let e = AnthropicError::RateLimit {
            message: "slow down".to_string(),
            retry_after: Some(30),
            info: Default::default(),
        };
        assert_eq!(e.retry_after(), Some(Duration::from_secs(30)));

        let o = AnthropicError::Overloaded {
            message: "busy".to_string(),
            retry_after: None,
            info: Default::default(),
        };
        assert_eq!(o.retry_after(), None);

        // The others have none unless it is in their info.
        let other = AnthropicError::API {
            message: "boom".to_string(),
            info: Default::default(),
        };
        assert_eq!(other.retry_after(), None);
    }

    // An unrecognized error `type` keeps the HTTP status it arrived with,
    // so callers can tell a 5xx from a 4xx.

    /// Body blallama (llama.cpp, Anthropic-compatible) sends with HTTP 500.
    #[cfg(feature = "client")]
    const BLALLAMA_500: &str = r#"{"type":"error","error":{"type":"unknown","message":"generation emitted a reserved chat-framing special token in free text; resample"}}"#;

    #[cfg(feature = "client")]
    fn headers<const N: usize>(
        headers: [(&'static str, &'static str); N],
    ) -> reqwest::header::HeaderMap {
        use reqwest::header::{HeaderName, HeaderValue};

        headers
            .into_iter()
            .map(|(name, value)| {
                (
                    HeaderName::from_static(name),
                    HeaderValue::from_static(value),
                )
            })
            .collect()
    }

    #[cfg(feature = "client")]
    fn anthropic(e: Error) -> AnthropicError {
        match e {
            Error::Anthropic(e) => e,
            other => panic!("expected Error::Anthropic, got {other:?}"),
        }
    }

    #[cfg(feature = "client")]
    #[test]
    fn test_error_response_unknown_type_keeps_status() {
        let e = anthropic(error_response(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            &headers([]),
            BLALLAMA_500,
        ));
        assert_eq!(e.status(), NonZeroU16::new(500));
        assert!(matches!(e, AnthropicError::Unknown { .. }));
        assert_eq!(
            e.to_string(),
            "unknown error (500): generation emitted a reserved \
             chat-framing special token in free text; resample"
        );

        // A 4xx stays a 4xx.
        let e = anthropic(error_response(
            reqwest::StatusCode::UNPROCESSABLE_ENTITY,
            &headers([]),
            r#"{"type":"error","error":{"type":"grammar_error","message":"x"}}"#,
        ));
        assert_eq!(e.status(), NonZeroU16::new(422));
    }

    #[cfg(feature = "client")]
    #[test]
    fn test_error_response_known_types_unchanged() {
        // Known variants keep the status implied by their `type`, and the
        // `retry-after` header still folds in.
        let e = anthropic(error_response(
            reqwest::StatusCode::from_u16(529).unwrap(),
            &headers([("retry-after", "7")]),
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        ));
        assert_eq!(
            e,
            AnthropicError::Overloaded {
                message: "Overloaded".to_string(),
                retry_after: Some(7),
                info: Default::default()
            }
        );
        assert_eq!(e.status(), NonZeroU16::new(529));

        let e = anthropic(error_response(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            &headers([]),
            r#"{"type":"error","error":{"type":"api_error","message":"boom"}}"#,
        ));
        assert_eq!(
            e,
            AnthropicError::API {
                message: "boom".to_string(),
                info: Default::default()
            }
        );
        assert_eq!(e.status(), NonZeroU16::new(500));
    }

    /// Live (Haiku 4.5, 2026-09-30): a whitespace-only stop sequence is an
    /// HTTP 400 — the same plain body whether or not `stream` is set.
    #[cfg(feature = "client")]
    #[test]
    fn test_error_response_whitespace_stop() {
        let e = anthropic(error_response(
            reqwest::StatusCode::BAD_REQUEST,
            &headers([]),
            include_str!("../test/data/stop/whitespace_stop.error.json"),
        ));
        assert!(matches!(e, AnthropicError::InvalidRequest { .. }));
        assert_eq!(
            e.message(),
            "stop_sequences: each stop sequence must contain non-whitespace"
        );
        assert_eq!(e.request_id(), Some("req_011CSYNTHETICSYNTHETIC00"));
        assert_eq!(e.status(), NonZeroU16::new(400));
    }

    /// Live (Haiku 4.5, 2026-12-23): what the API says when a thread can't
    /// be continued. The code decides; a 404 alone could be the model.
    #[cfg(feature = "client")]
    #[test]
    fn test_error_response_thread_codes() {
        use reqwest::StatusCode;

        for (status, body, code, lost) in [
            (
                StatusCode::NOT_FOUND,
                include_str!("../test/data/threads/not_found.error.json"),
                ErrorCode::ThreadNotFound,
                true,
            ),
            (
                StatusCode::BAD_REQUEST,
                include_str!(
                    "../test/data/threads/already_continued.error.json"
                ),
                ErrorCode::ThreadAlreadyContinued,
                true,
            ),
            (
                StatusCode::BAD_REQUEST,
                include_str!(
                    "../test/data/threads/fingerprint_mismatch.error.json"
                ),
                ErrorCode::ThreadFingerprintMismatch,
                false,
            ),
            (
                StatusCode::BAD_REQUEST,
                include_str!(
                    "../test/data/threads/unsupported_request.error.json"
                ),
                ErrorCode::ThreadUnsupportedRequest,
                false,
            ),
        ] {
            let error = error_response(status, &headers([]), body);
            assert_eq!(error.thread_lost(), lost, "{code:?}");
            let error = anthropic(error);
            assert_eq!(error.error_code(), Some(&code));
            assert_eq!(ErrorCode::from(code.name().to_string()), code);
            assert_eq!(
                error.status().map(NonZeroU16::get),
                Some(status.as_u16())
            );
            // Nothing in the error's body is dropped.
            let wire: serde_json::Value = serde_json::from_str(body).unwrap();
            let event = crate::stream::ErrorEvent::from(error);
            assert_eq!(serde_json::to_value(&event).unwrap(), wire);
        }

        let model = AnthropicError::new("not_found_error", "model: nope");
        assert!(!model.thread_lost());
    }

    #[test]
    fn test_error_details_keep_what_they_do_not_know() {
        const FUTURE: &str = r#"{"type":"invalid_request_error","message":"m",
            "details":{"error_code":"a_future_code","paths":["x"]}}"#;
        let error: AnthropicError = crate::utils::roundtrip(FUTURE);
        assert_eq!(
            error.error_code(),
            Some(&ErrorCode::Other("a_future_code".into()))
        );

        // Details that aren't an object don't cost the caller the error.
        const ODD: &str =
            r#"{"type":"not_found_error","message":"m","details":7}"#;
        let error: AnthropicError = serde_json::from_str(ODD).unwrap();
        assert_eq!(error.error_code(), None);
    }

    #[cfg(feature = "client")]
    #[test]
    fn test_error_response_non_json() {
        match error_response(
            reqwest::StatusCode::BAD_GATEWAY,
            &headers([]),
            "<html>bad gateway</html>",
        ) {
            Error::NonJsonResponse {
                status,
                body,
                retry_after: None,
            } => {
                assert_eq!(status, 502);
                assert_eq!(body, "<html>bad gateway</html>");
            }
            other => panic!("expected NonJsonResponse, got {other:?}"),
        }
    }

    #[cfg(feature = "client")]
    #[test]
    fn test_set_status() {
        // Fills a missing code on Unknown.
        let mut e = AnthropicError::Unknown {
            code: None,
            message: "x".to_string(),
            info: Default::default(),
        };
        e.set_status(503);
        assert_eq!(e.status(), NonZeroU16::new(503));

        // The response's status, not a code from its body.
        let mut e = AnthropicError::Unknown {
            code: NonZeroU16::new(408),
            message: "x".to_string(),
            info: Default::default(),
        };
        e.set_status(500);
        assert_eq!(e.status(), NonZeroU16::new(500));

        // The kind implies a status, but the response's own wins, and goes
        // where the error does.
        let mut e = AnthropicError::new("api_error", "x");
        e.set_status(500);
        assert_eq!(e, AnthropicError::new("api_error", "x"));
        e.set_status(503);
        assert_eq!(e.status(), NonZeroU16::new(503));
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(json["code"], 503);
        assert_eq!(serde_json::from_value::<AnthropicError>(json).unwrap(), e);
    }

    /// The docs: an `invalid_request_error` can be of any 4xx status, and only
    /// the response says which.
    #[cfg(feature = "client")]
    #[test]
    fn retrying_goes_by_the_real_status() {
        let body = r#"{"type":"error","error":
            {"type":"invalid_request_error","message":"m"}}"#;
        for (status, retryable) in
            [(400, false), (408, true), (409, true), (422, false)]
        {
            let code = reqwest::StatusCode::from_u16(status).unwrap();
            let error = error_response(code, &Default::default(), body);
            assert_eq!(error.is_retryable(), retryable, "{status}");
            let error = anthropic(error);
            assert_eq!(error.status().unwrap().get(), status);
            assert_eq!(error.is_retryable(), retryable, "{status}");
        }
        // What isn't the API's own answer is judged by its status too.
        for (status, retryable) in [(502, true), (404, false)] {
            let code = reqwest::StatusCode::from_u16(status).unwrap();
            let error =
                error_response(code, &Default::default(), "<html></html>");
            assert!(matches!(error, Error::NonJsonResponse { .. }));
            assert_eq!(error.is_retryable(), retryable, "{status}");
        }
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    async fn retrying_a_request_that_failed() {
        let http = build(builder());
        // Nothing listens there.
        let refused = http.get("http://127.0.0.1:1/").send().await;
        assert!(Error::from(refused.unwrap_err()).is_retryable());
        // It was never sent, and won't be.
        let unbuildable = http.get("no scheme").send().await.unwrap_err();
        assert!(!Error::from(unbuildable).is_retryable());

        let parse = serde_json::from_str::<u8>("{").unwrap_err();
        for error in [
            Error::Parse(parse),
            Error::UnexpectedResponse { message: "m" },
            Error::NoBatchResults { id: "b".into() },
            Error::InvalidInput {
                what: "file id",
                value: String::new(),
            },
            Error::from(response::UnknownError::Block { kind: "k".into() }),
            #[cfg(feature = "batch")]
            Error::from("a b".parse::<batch::Id>().unwrap_err()),
            Error::InsecureUrl { host: "h".into() },
            Error::UrlLogin { host: "h".into() },
        ] {
            assert!(!error.is_retryable(), "{error}");
        }

        // For want of a token, it goes by why there is none.
        use credential::Error as Why;
        let refused = http.get("http://127.0.0.1:1/").send().await;
        for why in [
            Why::TimedOut,
            Why::Http(refused.unwrap_err()),
            Why::Panicked,
            Why::InvalidIdentity,
            Why::Redirected { status: 307 },
        ] {
            let retryable = why.is_retryable();
            assert_eq!(
                retryable,
                matches!(why, Why::TimedOut | Why::Http(_)),
                "{why}"
            );
            let error = Arc::new(why);
            let refused = Error::TokenRefused {
                request_id: None,
                error: error.clone(),
            };
            assert_eq!(refused.is_retryable(), retryable, "{refused}");
            let error = Error::from(error);
            assert_eq!(error.is_retryable(), retryable, "{error}");
        }
    }

    /// `x-should-retry` goes over the code, and the code over the status.
    #[cfg(feature = "client")]
    #[test]
    fn retrying_goes_by_the_header_first() {
        let error = |status, code: &str, header: Option<&'static str>| {
            let body = format!(
                r#"{{"type":"error","error":{{"type":"api_error",
                "message":"m","details":{{"error_code":"{code}"}}}}}}"#
            );
            let status = reqwest::StatusCode::from_u16(status).unwrap();
            let headers = match header {
                Some(value) => headers([("x-should-retry", value)]),
                None => headers([]),
            };
            error_response(status, &headers, &body)
        };
        // One the docs say to retry, one they say not to, and one unknown.
        let (yes, no, new) =
            ("storage_not_ready", "enforced_spend_limit_reached", "new");
        for (status, code, header, retryable) in [
            (500, new, None, true),
            (400, new, None, false),
            (400, yes, None, true),
            (429, no, None, false),
            (500, yes, Some("false"), false),
            (400, no, Some("true"), true),
            // Not a word we can read: as if there were none.
            (500, new, Some("maybe"), true),
        ] {
            let error = error(status, code, header);
            let what = format!("{status} {code} {header:?}");
            assert_eq!(error.is_retryable(), retryable, "{what}");
            // It survives a round trip, and tells two errors apart.
            let error = anthropic(error);
            let json = serde_json::to_value(&error).unwrap();
            let back: AnthropicError = serde_json::from_value(json).unwrap();
            assert_eq!(back, error);
            assert_eq!(back.is_retryable(), retryable, "{what}");
        }
        assert_ne!(
            anthropic(error(400, new, None)),
            anthropic(error(422, new, None)),
        );
    }

    /// A server that never answers.
    #[cfg(feature = "client")]
    #[tokio::test]
    async fn a_timeout_is_worth_another_try() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", silent.local_addr().unwrap());
        let timeout = std::time::Duration::from_millis(50);
        let http = build(builder());
        let error = http.get(url).timeout(timeout).send().await.unwrap_err();
        assert!(error.is_timeout());
        assert!(Error::from(error).is_retryable());
    }

    #[cfg(feature = "client")]
    #[test]
    fn test_set_retry_after() {
        use std::time::Duration;

        let mut e = AnthropicError::RateLimit {
            message: "slow down".to_string(),
            retry_after: None,
            info: Default::default(),
        };
        e.set_retry_after(Some(30));
        assert_eq!(e.retry_after(), Some(Duration::from_secs(30)));

        let mut o = AnthropicError::Overloaded {
            message: "busy".to_string(),
            retry_after: None,
            info: Default::default(),
        };
        o.set_retry_after(Some(5));
        assert_eq!(o.retry_after(), Some(Duration::from_secs(5)));

        // A variant without the field has it in its info.
        let mut other = AnthropicError::API {
            message: "boom".to_string(),
            info: Default::default(),
        };
        other.set_retry_after(Some(99));
        assert_eq!(other.retry_after(), Some(Duration::from_secs(99)));
        assert_eq!(other.info().retry_after, Some(99));
    }

    #[test]
    fn test_retry_after_serde_roundtrip() {
        // Absent hint is skipped on serialize and round-trips to None.
        let none = AnthropicError::RateLimit {
            message: "x".to_string(),
            retry_after: None,
            info: Default::default(),
        };
        let json = serde_json::to_value(&none).unwrap();
        assert!(json.get("retry_after").is_none(), "should skip None");

        // A present hint serializes as a bare integer and survives a
        // round-trip through the derived Serialize + custom Deserialize.
        // (Deserialize always yields None — the header, not the body,
        // is the source — so we only assert the serialized shape here.)
        let some = AnthropicError::RateLimit {
            message: "x".to_string(),
            retry_after: Some(42),
            info: Default::default(),
        };
        let json = serde_json::to_value(&some).unwrap();
        assert_eq!(json["retry_after"], 42);
    }

    #[cfg(feature = "client")]
    #[test]
    fn test_parse_retry_after_header() {
        use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

        let mut headers = HeaderMap::new();
        assert_eq!(parse_retry_after(&headers), None, "absent header");

        headers.insert(RETRY_AFTER, HeaderValue::from_static("17"));
        assert_eq!(parse_retry_after(&headers), Some(17));

        // Surrounding whitespace is tolerated.
        headers.insert(RETRY_AFTER, HeaderValue::from_static(" 8 "));
        assert_eq!(parse_retry_after(&headers), Some(8));

        // HTTP-date form (legal but unused by Anthropic) → None, no panic.
        headers.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Wed, 21 Oct 2026 07:28:00 GMT"),
        );
        assert_eq!(parse_retry_after(&headers), None);
    }

    // Test the Client
    #[cfg(feature = "client")]
    use crate::{Prompt, prompt::message::Role, stream::FilterExt};

    // Note: This is a real key but it's been disabled. As is warned in the
    // docs above, do not use a string literal for a real key. There is no
    // TryFrom<&'static str> for Key for this reason.
    #[cfg(feature = "client")]
    const FAKE_API_KEY: &str = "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";

    #[cfg(feature = "client")]
    use crate::utils::load_api_key;

    #[cfg(all(feature = "client", feature = "log"))]
    fn init_log() {
        let mut log_builder = env_logger::Builder::from_default_env();
        log_builder
            .filter(None, log::LevelFilter::Debug)
            .try_init()
            .ok();
    }

    #[tokio::test]
    #[cfg(feature = "client")]
    async fn test_client_new() {
        #[cfg(feature = "log")]
        init_log();

        let client = Client::new(FAKE_API_KEY.to_string()).unwrap();
        assert_eq!(
            client.credential.key().await.unwrap().read(),
            FAKE_API_KEY.as_bytes()
        );

        // Apparently there isn't a way to check if the headers have been set
        // on the client. Making a request returns a builder but the headers
        // are not exposed.
    }

    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_client_message() {
        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        let prompt = Prompt::default()
            .messages([(Role::User, "Emit just the \"🙏\" emoji, please.")])
            .unwrap();
        let message =
            crate::utils::retry_transient("test_client_message", || {
                client.message(&prompt)
            })
            .await
            .unwrap();

        assert_eq!(Role::from(message.inner.role), Role::Assistant);
        assert!(message.to_string().contains("🙏"));
    }

    /// The small request fields, live: cache diagnostics across two turns
    /// whose `system` differs, a skill loaded into a container, the speed,
    /// and Sonnet 5.5's `between_tools` thinking.
    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_request_fields() {
        use crate::{
            Id,
            prompt::{Diagnostics, Skill, Speed, Thinking},
            response::{CacheMissReason, KnownCacheMissReason},
            tool::ServerMethodDef,
        };

        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();
        let send = async |prompt: Prompt| {
            crate::utils::retry_transient("test_request_fields", || {
                client.message(&prompt)
            })
            .await
            .unwrap()
        };

        let prompt = Prompt::user("Say hi.")
            .model(Id::Haiku45)
            .system("Be brief.")
            .add_tool(ServerMethodDef::code_execution())
            .container(Skill::anthropic("xlsx"))
            .speed(Speed::Standard)
            .diagnostics(Diagnostics::default())
            .cache();
        let first = send(prompt.clone()).await;
        assert_eq!(first.usage.speed, Some(Speed::Standard));
        assert!(first.cache_miss_reason().is_none());

        let prompt = prompt.system("Be kind.").diagnostics(&first);
        let second = send(prompt).await;
        assert!(matches!(
            second.cache_miss_reason(),
            Some(CacheMissReason::Known(
                KnownCacheMissReason::SystemChanged { .. }
            ))
        ));

        let prompt = Prompt::user("Say hi.")
            .model("claude-sonnet-5-5")
            .thinking(Thinking::BetweenTools);
        send(prompt).await;
    }

    /// Free, live placement probes: `count_tokens` runs full message
    /// validation *before* counting (and before rejecting server tools), so
    /// turn-order rules can be interrogated at zero token cost. These pin the
    /// **wire** rules for mid-conversation `system` turns and `tool_result`
    /// ordering, captured 2026-06-12. The docs disagree with the wire: they
    /// say a `system` turn may follow an assistant turn "ending in server
    /// tool *use*"; the validator demands ending in a server tool **result**,
    /// strict on the *last* block. [`Message::may_precede`] mirrors the
    /// validator, so if this test starts failing the predicate has drifted
    /// from the wire (or the wire moved).
    ///
    /// [`Message::may_precede`]: crate::prompt::message::Message
    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "requires a real API key (but free: count_tokens only)"]
    async fn test_count_tokens_validates_system_placement() {
        use serde_json::json;

        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        // Wire shapes from the probe run (see test/data/requests/
        // system_after_server_tool.json). No `tools` array: placement
        // validation fires first, and count_tokens rejects server-tool
        // definitions outright ("use the /v1/messages endpoint instead").
        let fetch_use = json!({
            "type": "server_tool_use",
            "id": "srvtoolu_01XAxdGfRL2vypN6SF17MJXT",
            "name": "web_fetch",
            "input": {"url": "https://httpbin.org/anything/1"}
        });
        let fetch_result = json!({
            "type": "web_fetch_tool_result",
            "tool_use_id": "srvtoolu_01XAxdGfRL2vypN6SF17MJXT",
            "content": {
                "type": "web_fetch_result",
                "url": "https://httpbin.org/anything/1",
                "retrieved_at": "2026-06-04T15:49:37.688665",
                "content": {
                    "type": "document",
                    "source": {
                        "type": "text",
                        "media_type": "text/plain",
                        "data": "{\"url\": \"…/anything/1\"}"
                    },
                    "title": "httpbin"
                }
            },
            "caller": {"type": "direct"}
        });
        let client_use = json!({
            "type": "tool_use",
            "id": "toolu_01A1B2C3D4E5F6G7H8J9K0L1",
            "name": "get_time",
            "input": {}
        });
        let client_result = json!({
            "type": "tool_result",
            "tool_use_id": "toolu_01A1B2C3D4E5F6G7H8J9K0L1",
            "content": "12:00"
        });
        let note = json!({"type": "text", "text": "note"});

        let opus = crate::Model::from(crate::Id::Opus48);
        let haiku = crate::Model::from(crate::Id::Haiku45);

        // (case, model, messages, Some(expected error fragment) | None = Ok)
        let cases = [
            (
                "system first is rejected (control: validation runs)",
                &opus,
                json!([{"role": "system", "content": "note"}]),
                Some("use the top-level 'system'"),
            ),
            (
                "system after assistant ending in server tool USE \
                 (the paused shape) is rejected — docs say otherwise",
                &opus,
                json!([
                    {"role": "user", "content": "fetch it"},
                    {"role": "assistant", "content": [note, fetch_use]},
                    {"role": "system", "content": "note"}
                ]),
                Some("ending in a server tool result"),
            ),
            (
                "system after a server-tool turn ending in TEXT is \
                 rejected — 'ending in' is strict on the last block",
                &opus,
                json!([
                    {"role": "user", "content": "fetch it"},
                    {"role": "assistant",
                     "content": [fetch_use, fetch_result, note]},
                    {"role": "system", "content": "note"}
                ]),
                Some("ending in a server tool result"),
            ),
            (
                "system after assistant ending in a server tool RESULT \
                 is accepted",
                &opus,
                json!([
                    {"role": "user", "content": "fetch it"},
                    {"role": "assistant",
                     "content": [note, fetch_use, fetch_result]},
                    {"role": "system", "content": "note"}
                ]),
                None,
            ),
            (
                "system followed by user is rejected",
                &opus,
                json!([
                    {"role": "user", "content": "hi"},
                    {"role": "system", "content": "note"},
                    {"role": "user", "content": "hi again"}
                ]),
                Some("must precede an 'assistant' message"),
            ),
            (
                "system ending the array is accepted",
                &opus,
                json!([
                    {"role": "user", "content": "hi"},
                    {"role": "system", "content": "note"}
                ]),
                None,
            ),
            (
                "system role is rejected per-model below Opus 4.8",
                &haiku,
                json!([
                    {"role": "user", "content": "hi"},
                    {"role": "system", "content": "note"}
                ]),
                Some("not supported on this model"),
            ),
            (
                "text before tool_result in a user turn is rejected — \
                 results must lead the message",
                &haiku,
                json!([
                    {"role": "user", "content": "time?"},
                    {"role": "assistant", "content": [client_use]},
                    {"role": "user", "content": [note, client_result]}
                ]),
                Some("immediately after"),
            ),
            (
                "tool_result first, text after is accepted",
                &haiku,
                json!([
                    {"role": "user", "content": "time?"},
                    {"role": "assistant", "content": [client_use]},
                    {"role": "user", "content": [client_result, note]}
                ]),
                None,
            ),
            (
                "abandoning a paused server tool is rejected — a \
                 server_tool_use without its result 400s once any turn \
                 follows it (the in-flight turn may only be resumed, last \
                 in the array, or dropped entirely)",
                &haiku,
                json!([
                    {"role": "user", "content": "fetch it"},
                    {"role": "assistant", "content": [note, fetch_use]},
                    {"role": "user", "content": "never mind — what is 2+2?"}
                ]),
                Some("without a corresponding"),
            ),
        ];

        for (case, model, messages, expect) in cases {
            // Sidestep `push_message` on purpose: half of these shapes are
            // illegal by our own `may_precede`, and the point is to ask the
            // *server's* validator, not ours.
            let prompt = Prompt {
                model: model.clone(),
                messages: serde_json::from_value(messages).unwrap(),
                ..Default::default()
            };

            let outcome = crate::utils::retry_transient(case, || {
                client.count_tokens(&prompt)
            })
            .await;
            match expect {
                None => {
                    assert!(outcome.is_ok(), "{case}: {outcome:?}");
                }
                Some(fragment) => {
                    let error = outcome.expect_err(case).to_string();
                    assert!(
                        error.contains(fragment),
                        "{case}: expected {fragment:?} in {error:?}"
                    );
                }
            }
        }
    }

    /// The real request reads what the pre-warm wrote, though its breakpoint
    /// is automatic and so past the shared prefix.
    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_prewarm() {
        let client = Client::new(load_api_key().await).unwrap();
        // New each time, or it could be warm already.
        let system = format!(
            "{:?}. Ignore the filler: {}",
            std::time::SystemTime::now(),
            "filler ".repeat(6000)
        );
        let prompt = Prompt::default()
            .model(crate::Id::Haiku55)
            .max_tokens(8)
            .system(system)
            .auto_cache()
            .unwrap();

        let warm = client.message(prompt.prewarm().unwrap()).await.unwrap();
        assert!(warm.is_prewarm());
        let written = warm.usage.cache_creation_input_tokens.unwrap();
        assert!(written > 0);

        let asked = prompt.add_message((Role::User, "Say OK.")).unwrap();
        let reply = client.message(&asked).await.unwrap();
        assert_eq!(reply.usage.cache_read_input_tokens, Some(written));
    }

    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_auto_cache() {
        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        // The prefix must clear the model's minimum cacheable length (4096
        // tokens on Haiku 4.5) or the breakpoint is silently ignored.
        // Repetition compresses poorly for humans but not for tokenizers —
        // each repeat is roughly one token, so this is ~6k tokens of prefix.
        let system = format!(
            "You are a terse test assistant. Ignore the filler: {}",
            "filler ".repeat(6000)
        );

        let prompt = Prompt::default()
            .model(crate::Id::Haiku45)
            .max_tokens(64)
            .system(system)
            .auto_cache()
            .unwrap()
            .add_message((Role::User, "Say `one` and nothing else."))
            .unwrap();

        // First request writes the cache (or reads a warm one from a
        // previous run within the TTL).
        let first = client.message(&prompt).await.unwrap();
        let wrote = first.usage.cache_creation_input_tokens.unwrap_or(0);
        let read = first.usage.cache_read_input_tokens.unwrap_or(0);
        assert!(
            wrote > 0 || read > 0,
            "first request neither wrote nor read cache: {:?}",
            first.usage,
        );

        // Growing the conversation and re-sending must read the prefix from
        // cache — the server re-places the breakpoint at the new end, which
        // is the whole point of the top-level param.
        let prompt = prompt
            .add_message(first)
            .unwrap()
            .add_message((Role::User, "Now say `two` and nothing else."))
            .unwrap();

        let second = client.message(&prompt).await.unwrap();
        assert!(
            second.usage.cache_read_input_tokens.unwrap_or(0) > 0,
            "second request did not read the cache: {:?}",
            second.usage,
        );
    }

    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_web_search_server_tool() {
        use crate::prompt::message::{Block, WebSearchToolResultContent};
        use crate::response::StopReason;
        use crate::tool::WebSearch;

        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        // Constrain the search to a single result on anthropic.com, so the
        // domain of whatever comes back is a deterministic invariant even
        // though search content is not.
        let mut prompt = Prompt::default()
            .model(crate::Id::Haiku45)
            .add_message((
                Role::User,
                // No "search anthropic.com": `allowed_domains` is a server-side
                // result filter the model can't see, so naming a domain in the
                // prompt makes it decline a restriction it can't express (#117).
                // The filter below still scopes results to anthropic.com.
                "Search and name one product Anthropic makes. \
                 Cite the page you used.",
            ))
            .unwrap()
            .add_tool(
                WebSearch::default()
                    .max_uses(1)
                    .allowed_domains(["anthropic.com"]),
            );

        // Collect result URLs from every assistant turn and drive the
        // server-side loop to completion, resuming on `pause_turn`.
        let collect =
            |content: &crate::prompt::message::Content| -> Vec<String> {
                content
                    .iter()
                    .filter_map(|b| match b {
                        Block::WebSearchToolResult {
                            content:
                                WebSearchToolResultContent::Results(results),
                            ..
                        } => Some(
                            results
                                .iter()
                                .map(|r| r.url.to_string())
                                .collect::<Vec<_>>(),
                        ),
                        _ => None,
                    })
                    .flatten()
                    .collect()
            };

        let mut total_searches = 0u64;
        let mut urls: Vec<String> = Vec::new();
        let mut pauses = 0u32;
        loop {
            let response = crate::utils::retry_transient(
                "test_web_search_server_tool",
                || client.message(&prompt),
            )
            .await
            .unwrap();
            if let Some(usage) = response.usage.server_tool_use {
                total_searches += usage.web_search_requests;
            }
            urls.extend(collect(&response.inner.content));

            if matches!(response.stop_reason, Some(StopReason::PauseTurn)) {
                pauses += 1;
                assert!(
                    pauses <= 5,
                    "runaway pause_turn loop: {pauses} pauses"
                );
                // `push_message` accepts the adjacent assistant turn because
                // the paused turn carries a server-tool-use block.
                prompt.push_message(response).unwrap();
                continue;
            }
            break;
        }

        // `max_uses` caps searches per turn, and the continuations are the
        // *same* turn, so the total must stay within the cap.
        assert!(total_searches >= 1, "the model should have searched once");
        assert!(
            total_searches <= 1,
            "searches exceeded max_uses: {total_searches}"
        );
        assert!(!urls.is_empty(), "expected at least one search result");
        assert!(
            urls.iter().all(|u| u.contains("anthropic.com")),
            "results must stay within the allowed domain: {urls:?}"
        );
    }

    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_programmatic_tool_calling() {
        // The live counterpart to `examples/programmatic_tool_calling.rs`: the
        // model calls our `query_sales` tool from inside the `code_execution`
        // container, we answer each pause with a `tool_result`-only turn and
        // resume the same container. Fake data makes "West" the unique max, so
        // the final answer is a deterministic invariant.
        use crate::prompt::message::{Block, Content, UserMessage};
        use crate::response::StopReason;
        use crate::tool::{
            self, Caller, CustomMethodDef, KnownCaller, ServerMethodDef,
        };

        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        let revenue = |region: &str| match region {
            "West" => 98_000,
            "East" => 72_000,
            "Central" => 65_000,
            "North" => 54_000,
            "South" => 81_000,
            _ => 0,
        };

        let query_sales = CustomMethodDef::builder("query_sales")
            .description(
                "Look up sales revenue for a region. Returns JSON like \
                 {\"region\": \"West\", \"revenue\": 12345}.",
            )
            .schema(crate::json!({
                "type": "object",
                "properties": { "region": { "type": "string" } },
                "required": ["region"],
            }))
            .programmatic()
            .build()
            .unwrap();

        let mut prompt = Prompt::default()
            .model(crate::Id::Sonnet46)
            .add_tool(ServerMethodDef::code_execution())
            .add_tool(query_sales)
            .add_message((
                Role::User,
                "For West, East, Central, North, and South, call query_sales \
                 for each and tell me which region had the highest revenue. \
                 Do the lookups in code.",
            ))
            .unwrap();

        let mut calls_made = 0u32;
        let mut pauses = 0u32;
        let answer = loop {
            let response = crate::utils::retry_transient(
                "test_programmatic_tool_calling",
                || client.message(&prompt),
            )
            .await
            .unwrap();

            if let Some(container) = response.container.as_deref() {
                prompt.container = Some(container.into());
            }

            if !matches!(response.stop_reason, Some(StopReason::ToolUse)) {
                break response;
            }

            pauses += 1;
            assert!(pauses <= 20, "runaway programmatic-call loop: {pauses}");

            let calls: Vec<tool::Use> = response
                .inner
                .content
                .iter()
                .filter_map(|block| match block {
                    Block::ToolUse { call }
                        if matches!(
                            &call.caller,
                            Some(Caller::Known(
                                KnownCaller::CodeExecution20260120 { .. }
                            ))
                        ) =>
                    {
                        Some(call.clone())
                    }
                    _ => None,
                })
                .collect();
            assert!(
                !calls.is_empty(),
                "stop_reason was tool_use but no programmatic call was present"
            );

            prompt.push_message(response).unwrap();
            // Every call from this turn is answered in ONE user message. The
            // model may batch them (asyncio.gather issued all five in one
            // turn on 2026-09-28); one message per result would leave the
            // rest unanswered, which push_message rightly refuses.
            let results: Content = calls
                .into_iter()
                .map(|call| {
                    calls_made += 1;
                    let region = call.input["region"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let payload = crate::json!({
                        "region": region,
                        "revenue": revenue(&region),
                    })
                    .to_string();
                    Block::from(tool::Result::new(call.id, payload))
                })
                .collect();
            prompt.push_message(UserMessage::from(results)).unwrap();
        };

        assert_eq!(
            answer.stop_reason,
            Some(StopReason::EndTurn),
            "expected the container loop to finish"
        );
        assert!(
            calls_made >= 5,
            "the model should have queried all five regions, got {calls_made}"
        );
        assert!(
            answer.to_string().contains("West"),
            "the answer should name West (the max): {answer}"
        );
    }

    /// Dynamic filtering, twice: the turn's encrypted output must survive our
    /// types well enough for the API to take it back.
    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_web_search_dynamic_filtering() {
        use crate::prompt::message::{Block, CodeExecutionResultContent};
        use crate::tool::WebSearch;

        let client = Client::new(load_api_key().await).unwrap();
        let mut prompt = Prompt::default()
            .model("claude-haiku-5-5")
            .add_message((
                Role::User,
                "Use web_search once, from code, to look up the capital of \
                 Portugal, and print the result. Then answer in one word.",
            ))
            .unwrap()
            .add_tool(WebSearch::latest().max_uses(1));

        let response = client.message(&prompt).await.unwrap();
        assert!(
            response.inner.content.iter().any(|b| matches!(
                b,
                Block::CodeExecutionToolResult {
                    content: CodeExecutionResultContent::Encrypted { .. },
                    ..
                }
            )),
            "{:?}",
            response.inner.content
        );
        assert!(response.inner.content.iter().all(Block::is_modeled));

        prompt.push_message(response).unwrap();
        prompt
            .push_message((Role::User, "And of Spain? No tools."))
            .unwrap();
        client.message(&prompt).await.unwrap();
    }

    /// The MCP connector against a public server that needs no token: a
    /// listing, a call and its result, which the API takes back; then the
    /// listing pinned.
    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_mcp_connector() {
        use crate::prompt::message::Block;
        use crate::tool::{McpServer, McpToolset};

        let client = Client::new(load_api_key().await)
            .unwrap()
            .beta(crate::Beta::McpClient20261121);
        let toolset =
            McpToolset::new("deepwiki").allow(["read_wiki_structure"]);
        let mut prompt = Prompt::user(
            "Use the tool to list the documentation topics of the GitHub \
             repository serde-rs/serde, then reply with just the first topic.",
        )
        .model(crate::Id::Haiku45)
        .add_mcp_server(McpServer::new(
            "deepwiki",
            "https://mcp.deepwiki.com/mcp",
        ))
        .add_tool(toolset.clone());

        let response = client.message(&prompt).await.unwrap();
        let content = response.inner.content.clone();
        assert!(content.iter().any(Block::is_mcp_tool_use), "{content:?}");
        assert!(content.iter().any(Block::is_mcp_tool_result));
        let listing = content.mcp_tool_listings().next().unwrap().clone();

        prompt.push_message(response).unwrap();
        prompt
            .push_message((Role::User, "Reply with only OK."))
            .unwrap();
        let response = client.message(&prompt).await.unwrap();
        let relisted = response.inner.content.mcp_tool_listings().count();
        assert_eq!(relisted, 0, "the listing sent back is used");

        prompt.messages.truncate(1);
        prompt.tools = Some(vec![toolset.pin(listing.tools).into()]);
        let response = client.message(&prompt).await.unwrap();
        assert_eq!(response.inner.content.mcp_tool_listings().count(), 0);
        assert!(response.inner.content.iter().any(Block::is_mcp_tool_use));
    }

    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_web_fetch_server_tool() {
        use crate::prompt::message::{Block, WebFetchToolResultContent};
        use crate::response::StopReason;
        use crate::tool::WebFetch;

        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        // Hand the model a concrete URL and constrain fetches to that host, so
        // the fetched URL is a deterministic invariant even though page
        // content is not. A real content page (not the RFC 2606
        // `example.com` placeholder, which Haiku refuses to fetch) that does
        // not redirect cross-domain (which would trip `url_not_allowed`).
        const URL: &str = "https://www.rust-lang.org";
        let mut prompt = Prompt::default()
            .model(crate::Id::Haiku45)
            .add_message((
                Role::User,
                format!(
                    "Use the web_fetch tool to fetch {URL} and quote one \
                     sentence from the page verbatim, with a citation."
                ),
            ))
            .unwrap()
            .add_tool(
                WebFetch::default()
                    .max_uses(2)
                    .allowed_domains(["rust-lang.org", "www.rust-lang.org"])
                    .citations(true),
            );

        // Collect the URL of every successful fetch across all assistant turns.
        let collect =
            |content: &crate::prompt::message::Content| -> Vec<String> {
                content
                    .iter()
                    .filter_map(|b| match b {
                        Block::WebFetchToolResult {
                            content:
                                WebFetchToolResultContent::Result { url, .. },
                            ..
                        } => Some(url.to_string()),
                        _ => None,
                    })
                    .collect()
            };

        let mut total_fetches = 0u64;
        let mut urls: Vec<String> = Vec::new();
        let mut pauses = 0u32;
        loop {
            let response = crate::utils::retry_transient(
                "test_web_fetch_server_tool",
                || client.message(&prompt),
            )
            .await
            .unwrap();
            if let Some(usage) = response.usage.server_tool_use {
                total_fetches += usage.web_fetch_requests;
            }
            urls.extend(collect(&response.inner.content));

            if matches!(response.stop_reason, Some(StopReason::PauseTurn)) {
                pauses += 1;
                assert!(
                    pauses <= 5,
                    "runaway pause_turn loop: {pauses} pauses"
                );
                prompt.push_message(response).unwrap();
                continue;
            }
            break;
        }

        assert!(total_fetches >= 1, "the model should have fetched once");
        assert!(
            total_fetches <= 2,
            "fetches exceeded max_uses: {total_fetches}"
        );
        assert!(!urls.is_empty(), "expected at least one fetch result");
        assert!(
            urls.iter().all(|u| u.contains("rust-lang.org")),
            "fetches must stay within the allowed domain: {urls:?}"
        );
    }

    #[tokio::test]
    #[cfg(feature = "client")]
    #[ignore = "This test requires a real API key."]
    async fn test_code_execution_server_tool() {
        use crate::prompt::message::{
            BashCodeExecutionResultContent, Block,
            TextEditorCodeExecutionResultContent,
        };
        use crate::response::StopReason;
        use crate::tool::ServerMethodDef;

        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        // Exercise both sub-tools: create a file with the text editor, then
        // sum its lines with bash. The sum (15) is the invariant. The model
        // chooses its own tools and sometimes writes the file from bash
        // instead (2026-09-28), which would leave the editor's `Create`
        // result untested; so the prompt names the command, and a run
        // without it is retried fresh, up to three times, before failing.
        // Needs a model that supports `code_execution_20260120` (not Haiku).
        let mut saw_create = false;
        let mut saw_bash = false;
        for attempt in 1..=3 {
            let mut prompt = Prompt::default()
                .model(crate::Id::Sonnet46)
                .add_message((
                    Role::User,
                    "Using the code execution tool: first use the text \
                     editor's `create` command (not bash) to create the file \
                     /tmp/nums.txt with the numbers 1, 2, 3, 4, 5 one per \
                     line, then run a bash command that sums those numbers \
                     and prints only the total.",
                ))
                .unwrap()
                .add_tool(ServerMethodDef::code_execution());

            saw_create = false;
            saw_bash = false;
            let mut pauses = 0u32;
            loop {
                let response = crate::utils::retry_transient(
                    "test_code_execution_server_tool",
                    || client.message(&prompt),
                )
                .await
                .unwrap();

                for block in response.inner.content.iter() {
                    match block {
                        Block::TextEditorCodeExecutionToolResult {
                            content:
                                TextEditorCodeExecutionResultContent::Create {
                                    ..
                                },
                            ..
                        } => saw_create = true,
                        Block::BashCodeExecutionToolResult {
                            content:
                                BashCodeExecutionResultContent::Result {
                                    stdout,
                                    ..
                                },
                            ..
                        } if stdout.contains("15") => saw_bash = true,
                        _ => {}
                    }
                }

                if matches!(response.stop_reason, Some(StopReason::PauseTurn)) {
                    pauses += 1;
                    assert!(pauses <= 5, "runaway pause_turn loop: {pauses}");
                    prompt.push_message(response).unwrap();
                    continue;
                }
                break;
            }

            if saw_create {
                break;
            }
            eprintln!(
                "test_code_execution_server_tool: attempt {attempt} made no \
                 text_editor create; retrying fresh"
            );
        }

        assert!(saw_create, "expected a text_editor create result");
        assert!(saw_bash, "expected a bash result whose stdout sums to 15");
    }

    #[test]
    #[cfg(feature = "client")]
    fn test_base_url() {
        let client = Client::new(FAKE_API_KEY.to_string())
            .unwrap()
            .base_url("http://localhost:11434")
            .unwrap();

        assert_eq!(
            client.messages_url.as_str(),
            "http://localhost:11434/v1/messages"
        );
        assert_eq!(
            client.batch_url.as_str(),
            "http://localhost:11434/v1/messages/batches"
        );
        assert_eq!(
            client.models_url.as_str(),
            "http://localhost:11434/v1/models"
        );
        assert_eq!(
            client.count_tokens_url.as_str(),
            "http://localhost:11434/v1/messages/count_tokens"
        );

        // Invalid URL should error.
        let client = Client::new(FAKE_API_KEY.to_string()).unwrap();
        assert!(client.base_url("not a url").is_err());
    }

    #[test]
    #[cfg(feature = "client")]
    fn test_base_url_keeps_a_path_prefix() {
        for base in [
            "https://gw.example/anthropic",
            "https://gw.example/anthropic/",
        ] {
            let client = Client::new(FAKE_API_KEY.to_string())
                .unwrap()
                .base_url(base)
                .unwrap();

            assert_eq!(
                client.messages_url.as_str(),
                "https://gw.example/anthropic/v1/messages"
            );
            assert_eq!(
                client.batch_url.as_str(),
                "https://gw.example/anthropic/v1/messages/batches"
            );
            assert_eq!(
                client.models_url.as_str(),
                "https://gw.example/anthropic/v1/models"
            );
            assert_eq!(
                client.count_tokens_url.as_str(),
                "https://gw.example/anthropic/v1/messages/count_tokens"
            );
            assert_eq!(
                client.files_url.as_str(),
                "https://gw.example/anthropic/v1/files"
            );
            assert_eq!(
                client.skills_url.as_str(),
                "https://gw.example/anthropic/v1/skills"
            );
        }
    }

    /// A second base replaces the first, whatever its path was.
    #[test]
    #[cfg(feature = "client")]
    fn test_base_url_can_be_changed() {
        let client = Client::new(FAKE_API_KEY.to_string()).unwrap();
        let urls = |client: &Client| {
            [
                &client.messages_url,
                &client.batch_url,
                &client.models_url,
                &client.count_tokens_url,
                &client.files_url,
                &client.skills_url,
            ]
            .map(|url| url.to_string())
        };
        let default = urls(&client);
        for base in [
            "https://gw.example",
            "https://gw.example/anthropic/",
            "https://gw.example/a%20b/v1",
        ] {
            let once = client.clone().base_url(base).unwrap();
            let twice = once.clone().base_url(base).unwrap();
            assert_eq!(urls(&twice), urls(&once));
            let back = once.base_url("https://api.anthropic.com").unwrap();
            assert_eq!(urls(&back), default);
        }

        // An endpoint of your own keeps all of its path, escaped once.
        let mut client = client;
        let own = "https://a.example/my%20api/chat?team=1";
        client.messages_url = Arc::new(Url::parse(own).unwrap());
        let client = client.base_url("https://b.example/x%2Fy/").unwrap();
        assert_eq!(
            client.messages_url.as_str(),
            "https://b.example/x%2Fy/my%20api/chat?team=1"
        );
    }

    /// The base's query goes with every request, as the endpoint's own does.
    #[test]
    #[cfg(feature = "client")]
    fn test_base_url_keeps_its_query() {
        let mut client = Client::new(FAKE_API_KEY.to_string()).unwrap();
        let own = "https://a.example/v1/messages?team=1&api-version=2";
        client.messages_url = Arc::new(Url::parse(own).unwrap());
        let client = client
            .base_url("https://gw.example/a?api-version=3")
            .unwrap();
        assert_eq!(
            client.models_url.as_str(),
            "https://gw.example/a/v1/models?api-version=3"
        );
        // Of the same name, the base's.
        assert_eq!(
            client.messages_url.as_str(),
            "https://gw.example/a/v1/messages?team=1&api-version=3"
        );
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_client_stream() {
        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        let prompt = Prompt::default()
            .messages([(Role::User, "Emit just the \"🙏\" emoji, please.")])
            .unwrap();
        let stream =
            crate::utils::retry_transient("test_client_stream", || {
                client.stream(&prompt)
            })
            .await
            .unwrap();

        let msg: String = stream.text().try_collect().await.unwrap();

        assert_eq!(msg, "🙏");
    }

    /// Compact on demand, then carry on from the signed block; clear a tool
    /// result; and compare the count with and without the clearing.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_client_context_management() {
        use crate::{
            Id,
            beta::Beta,
            prompt::{ClearToolUses, Compaction, context::Trigger},
            response::{AppliedEdit, StopReason},
            tool,
        };

        #[cfg(feature = "log")]
        init_log();

        let client = Client::new(load_api_key().await)
            .unwrap()
            .beta(Beta::CompactOnDemand)
            .beta(Beta::ContextManagement);
        let name = "test_client_context_management";

        let mut chat = Prompt::default()
            .model(Id::Haiku55)
            .messages([
                (Role::User, "My lamp is called Bob. Say ok."),
                (Role::Assistant, "ok"),
            ])
            .unwrap();
        let ask = chat.clone().compaction(Compaction::summarize());
        let summary =
            crate::utils::retry_transient(name, || client.message(&ask))
                .await
                .unwrap();
        assert_eq!(summary.stop_reason, Some(StopReason::Compaction));
        assert!(summary.usage.billed().output_tokens > 0);

        chat.messages = vec![summary.into()];
        chat.push_message((Role::User, "What is my lamp called?"))
            .unwrap();
        let reply =
            crate::utils::retry_transient(name, || client.message(&chat))
                .await
                .unwrap();
        assert!(reply.to_string().contains("Bob"), "{reply}");

        let mut prompt = Prompt::user("Weather in Oslo and Rome?")
            .model(Id::Haiku45)
            .add_tool(tool::CustomMethodDef::simple("weather", "Get it."));
        // Long results: ones as short as the placeholder are not counted.
        for (id, weather) in [("toolu_1", "3C, snow. "), ("toolu_2", "15C. ")] {
            let weather = weather.repeat(100);
            let call = tool::Use::new("weather", serde_json::json!({}));
            prompt.push_message(call.with_id(id)).unwrap();
            prompt.push_message(tool::Result::new(id, weather)).unwrap();
        }
        let whole = client.count_tokens(&prompt).await.unwrap();
        let prompt = prompt.context_management(
            ClearToolUses::default()
                .trigger(Trigger::tool_uses(1))
                .keep(1),
        );
        let cleared = client.count_tokens(&prompt).await.unwrap();
        assert!(cleared < whole, "{cleared} of {whole}");
        let reply =
            crate::utils::retry_transient(name, || client.message(&prompt))
                .await
                .unwrap();
        assert!(matches!(
            reply.context_management.unwrap().applied_edits.as_slice(),
            [AppliedEdit::ClearToolUses {
                cleared_tool_uses: 1,
                ..
            }]
        ));
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_client_count_tokens() {
        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        let prompt = Prompt::default()
            .messages([(Role::User, "Hello, world!")])
            .unwrap();
        let count =
            crate::utils::retry_transient("test_client_count_tokens", || {
                client.count_tokens(&prompt)
            })
            .await
            .unwrap();

        assert!(count > 0, "Token count should be positive");
        assert!(count.meta().request_id.is_some());
    }

    /// The headers this crate reads are still what the API sends: on a
    /// message, on a stream, and on the message assembled from it.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_client_meta() {
        let key = load_api_key().await;
        let client = Client::new(key).unwrap();
        let prompt = Prompt::user("Hi").max_tokens(1.try_into().unwrap());

        // No values in the failures: they name the account.
        let check = |meta: &response::Meta| {
            assert!(meta.request_id.is_some());
            assert!(meta.organization_id.is_some());
            assert!(meta.workspace_id.is_some());
            let limits = &meta.rate_limits;
            assert!(limits.requests.is_some());
            assert!(limits.tokens.is_some());
            assert!(limits.input_tokens.is_some());
            assert!(limits.output_tokens.is_some());
        };

        let message = crate::utils::retry_transient("test_client_meta", || {
            client.message(&prompt)
        })
        .await
        .unwrap();
        check(message.meta());

        let stream = crate::utils::retry_transient("test_client_meta", || {
            client.stream(&prompt)
        })
        .await
        .unwrap();
        check(stream.meta());
        let events: Vec<_> = stream.with_message().try_collect().await.unwrap();
        let message = events.iter().find_map(|event| match event {
            crate::stream::Event::Message { message } => Some(message),
            _ => None,
        });
        check(message.unwrap().meta());
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_client_models() {
        #[cfg(feature = "log")]
        init_log();

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        let models =
            crate::utils::retry_transient("test_client_models", || {
                client.models()
            })
            .await
            .unwrap();
        assert!(!models.is_empty());
        for model in models.iter() {
            dbg!(&model);
            assert!(!model.display_name.is_empty());

            // `Display` (the hand-written `Id::name` match) and serde (the
            // `#[serde(rename = ...)]` attributes on `Id`) are
            // independent sources of truth for a model's wire id. Assert they
            // agree for every model the live API reports, so a typo or stale
            // entry in either can't slip in unnoticed — this is what lets us
            // point the docs at `Id` instead of hand-listing ids.
            let display = model.id.to_string();
            let serde = serde_json::to_value(&model.id).unwrap();
            let serde =
                serde.as_str().expect("a model id serializes to a string");
            assert_eq!(
                serde, display,
                "serde and Display disagree for model {:?}",
                model.id
            );

            // A model the API offers but the `Id` enum lacks falls
            // through to `Id::Custom`. Not a failure — we deliberately skip
            // some (e.g. Opus 4.7) — but surface it so the gap is visible.
            if let crate::model::Model::Custom(name) = &model.id {
                eprintln!("note: API model not in Id: {name}");
            }
        }
    }

    /// A tiny batch through its whole life: submitted, canceled, polled to
    /// its end, deleted. It touches no batch but its own, and does not list:
    /// a list returns every batch of the workspace, which a neighbouring
    /// test's logging would then print (CI runs the live tests together).
    /// The list endpoint is covered by its captured fixtures.
    #[cfg(all(feature = "batch", feature = "client"))]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_batch_lifecycle() {
        use crate::batch::{Batch, Status};

        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        let prompt = Prompt::user("Hi").max_tokens(1);
        let tagged = [("my-first-request", prompt)];
        let mut pending = client.tagged_batch(tagged).await.unwrap();
        let id = pending.meta().id.clone();

        let canceled = client.batch_cancel(&pending).await.unwrap();
        assert!(matches!(canceled.status, Status::Canceling));
        assert!(canceled.cancel_initiated_at.is_some());

        let ready = loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            match client.batch_poll(pending).await.unwrap() {
                Batch::Ready(ready) => break ready,
                Batch::Pending(still) => pending = still,
            }
        };
        assert_eq!(client.batch_meta(&ready).await.unwrap(), *ready.meta());
        assert_eq!(client.batch_results(&ready).await.unwrap().len(), 1);

        assert_eq!(client.batch_delete(&ready).await.unwrap().id, id);
        assert!(matches!(
            client.batch_meta(&ready).await.unwrap_err(),
            Error::Anthropic(AnthropicError::NotFound { .. })
        ));
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_client_model() {
        let key = load_api_key().await;
        let client = Client::new(key).unwrap();

        // An alias answers with the dated id.
        let info = client.model(crate::Id::Haiku45).await.unwrap();
        assert_eq!(info.id, crate::Id::Haiku45_20251001);
        assert_eq!(info.line, Some(crate::model::Line::Haiku));
    }

    /// The captured error bodies (2026-12-23), whole: read as the client
    /// reads them, then written back.
    #[cfg(feature = "client")]
    #[test]
    fn captured_errors_keep_everything() {
        let read = |status: u16, body: &str| {
            let error = anthropic(error_response(
                reqwest::StatusCode::from_u16(status).unwrap(),
                &headers([("request-id", "req_header")]),
                body,
            ));
            let event = crate::stream::ErrorEvent::from(error);
            let captured: serde_json::Value =
                serde_json::from_str(body).unwrap();
            assert_eq!(serde_json::to_value(&event).unwrap(), captured);
            AnthropicError::from(event)
        };

        let error = read(
            404,
            include_str!("../test/data/errors/not_found.error.json"),
        );
        assert!(matches!(error, AnthropicError::NotFound { .. }));
        assert_eq!(error.message(), "model: claude-nope");
        // The body's own id, not the header's.
        assert_eq!(error.request_id(), Some("req_011CSYNTHETICSYNTHETIC00"));
        assert_eq!(error.error_code(), None);

        let error = read(
            400,
            include_str!(
                "../test/data/errors/media_processing_failed.error.json"
            ),
        );
        assert_eq!(error.kind(), "invalid_request_error");
        assert_eq!(error.error_code(), Some(&"media_processing_failed".into()));
        let details = error.info().details.as_ref().unwrap();
        assert_eq!(details.other["paths"][0], "messages.0.content.0");

        let error = read(
            400,
            include_str!(
                "../test/data/errors/resumption_token_invalid.error.json"
            ),
        );
        assert_eq!(
            error.error_code(),
            Some(&"resumption_token_invalid".into())
        );
    }

    #[cfg(feature = "client")]
    #[test]
    fn request_id_falls_back_to_the_header() {
        let error = anthropic(error_response(
            reqwest::StatusCode::CONFLICT,
            &headers([("request-id", "req_1")]),
            r#"{"error":{"type":"conflict_error","message":"x"}}"#,
        ));
        assert_eq!(error.request_id(), Some("req_1"));
        assert_eq!(error.status(), NonZeroU16::new(409));
    }

    /// Where a caller most needs to know what is left, and until when. It
    /// doesn't make the error another than its round trip.
    #[cfg(feature = "client")]
    #[test]
    fn a_failed_response_has_its_meta() {
        const LIMITED: &str =
            r#"{"error":{"type":"rate_limit_error","message":"x"}}"#;
        let read = |headers: &reqwest::header::HeaderMap| {
            let status = reqwest::StatusCode::TOO_MANY_REQUESTS;
            anthropic(error_response(status, headers, LIMITED))
        };
        let error = read(&headers([
            ("request-id", "req_1"),
            ("anthropic-ratelimit-requests-limit", "50"),
            ("anthropic-ratelimit-requests-remaining", "0"),
            ("anthropic-ratelimit-requests-reset", "2026-12-23T20:04:11Z"),
            ("x-should-retry", "false"),
        ]));
        assert_eq!(error.request_id(), Some("req_1"));
        let requests = error.meta().rate_limits.requests.unwrap();
        assert_eq!((requests.limit, requests.remaining), (50, 0));
        assert_eq!(error.should_retry(), Some(false));

        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["should_retry"], false);
        let back: AnthropicError = serde_json::from_value(json).unwrap();
        assert_eq!(back, error);

        assert_eq!(read(&headers([])).should_retry(), None);
        let odd = headers([("x-should-retry", "maybe")]);
        assert_eq!(read(&odd).should_retry(), None);
    }

    /// Every variant's JSON reads back as itself, an unknown kind's too.
    #[test]
    fn errors_round_trip() {
        for kind in [
            "invalid_request_error",
            "authentication_error",
            "billing_error",
            "permission_error",
            "not_found_error",
            "conflict_error",
            "request_too_large",
            "rate_limit_error",
            "api_error",
            "overloaded_error",
            "timeout_error",
            "a_new_error",
        ] {
            let mut error = AnthropicError::new(kind, "why");
            assert_eq!(error.kind(), kind);
            assert_eq!(
                matches!(error, AnthropicError::Unknown { .. }),
                kind == "a_new_error"
            );
            error.info_mut().meta.request_id = Some("req_1".into());
            error.info_mut().should_retry = Some(true);
            error.info_mut().details = Some(ErrorDetails::new("some_code"));
            let json = serde_json::to_string(&error).unwrap();
            let back: AnthropicError = serde_json::from_str(&json).unwrap();
            assert_eq!(back, error);
        }
    }

    /// A synthetic error (an expired or canceled batch item) has no kind to
    /// write, and none when read back.
    #[test]
    fn a_synthetic_error_round_trips() {
        let error = AnthropicError::Unknown {
            code: NonZeroU16::new(408),
            message: "Batch result expired".into(),
            info: Default::default(),
        };
        let json = serde_json::to_string(&error).unwrap();
        let back: AnthropicError = serde_json::from_str(&json).unwrap();
        assert_eq!(back, error);
        assert_eq!(
            back.to_string(),
            "unknown error (408): Batch result expired"
        );
    }

    /// Retry logic goes by the status: a body's own `code` never stands in
    /// for it, not even where there was no status (mid-stream).
    #[cfg(feature = "client")]
    #[test]
    fn the_http_status_wins_over_a_body_code() {
        for code in ["1302", "404"] {
            let body = format!(
                r#"{{"type":"error","error":{{"type":"weird",
                    "message":"busy","code":{code}}}}}"#
            );
            let error = anthropic(error_response(
                reqwest::StatusCode::SERVICE_UNAVAILABLE,
                &headers([]),
                &body,
            ));
            assert_eq!(error.status(), NonZeroU16::new(503));
        }
        let mid_stream: AnthropicError =
            serde_json::from_str(r#"{"type":"weird","code":1302}"#).unwrap();
        assert_eq!(mid_stream.status(), None);
    }

    /// Another server's idea of the extra fields doesn't lose the error.
    #[test]
    fn oddly_shaped_extras_are_ignored() {
        let error: AnthropicError = serde_json::from_str(
            r#"{"type":"api_error","message":null,"code":"E1",
                "details":"none","request_id":7}"#,
        )
        .unwrap();
        assert_eq!(error, AnthropicError::new("api_error", ""));
    }

    /// A search called beside a client tool waits for its result, and its own
    /// opens the reply.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_waiting_server_tool_use_live() {
        let client = Client::new(load_api_key().await).unwrap();
        let mut prompt: Prompt = serde_json::from_str(include_str!(
            "../test/data/requests/waiting_mixed.json"
        ))
        .unwrap();
        let reply = client.message(&prompt).await.unwrap();
        // It is up to the model to call both at once, and it did each time.
        let call = reply.tool_uses().next().expect("a client call");
        let result = call.result("12:00");
        prompt.push_message(reply).unwrap();
        prompt.push_message(result).unwrap();
        assert_eq!(prompt.unfinished_server_tool_uses().len(), 1);

        let reply = client.message(&prompt).await.unwrap();
        prompt.push_message(reply).unwrap();
        assert!(prompt.unfinished_server_tool_uses().is_empty());
        prompt.push_message((Role::User, "Thanks.")).unwrap();
        client.count_tokens(&prompt).await.unwrap();
    }

    /// Fallbacks and resumption are accepted together, and an error says
    /// which request it was.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_fallbacks_and_resumption_live() {
        use crate::{Id, prompt::Fallback, response::IncompleteBlock};

        let client = Client::new(crate::utils::load_api_key().await)
            .unwrap()
            .beta(Beta::ServerSideFallback)
            .beta(Beta::Resumption);
        let prompt = Prompt::user("Describe a lighthouse in 300 words.")
            .model(Id::Sonnet55)
            .fallbacks([Fallback::new(Id::Sonnet5).thinking(None)])
            .resumable()
            .max_tokens(400);
        let reply = client.message(&prompt).await.unwrap();
        assert!(!reply.used_fallback());
        assert!(reply.usage.iterations.is_some());
        assert!(reply.stop_details.is_some());
        assert!(!matches!(
            reply.incomplete_content.as_deref(),
            None | Some([IncompleteBlock::Other(_), ..])
        ));

        let error = client
            .message(prompt.fallbacks([Id::Sonnet55]))
            .await
            .expect_err("a model can't fall back to itself");
        let error = anthropic(error);
        assert_eq!(error.kind(), "invalid_request_error");
        assert!(error.request_id().unwrap().starts_with("req_"));
    }
}
