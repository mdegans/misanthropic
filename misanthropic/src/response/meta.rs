//! [`Meta`]: what the headers of a response say.

use std::{borrow::Cow, time::SystemTime};

use reqwest::header::{HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};

use crate::WorkspaceId;

/// What the [headers] of a response say about it: the id to quote to
/// support, whom it counted against, and what is left of the [`RateLimits`].
///
/// [`Message::meta`], [`Stream::meta`], [`TokenCount::meta`] and, for a
/// response that failed, [`AnthropicError::meta`] have it, and
/// it is empty where nothing came over HTTP (a batch result, a mock, a
/// deserialized message). It is not part of the message: it is neither
/// serialized with it nor compared. For the other endpoints, call
/// [`Client::get_raw`] and convert from the response's `headers()`.
///
/// ```rust,no_run
/// # use misanthropic::Prompt;
/// # #[cfg(feature = "client")]
/// # async fn example(
/// #     client: misanthropic::Client,
/// # ) -> misanthropic::client::Result<()> {
/// let message = client.message(Prompt::user("Hi!")).await?;
/// let meta = message.meta();
/// if let Some(id) = &meta.request_id {
///     println!("request {id}");
/// }
/// if let Some(output) = &meta.rate_limits.output_tokens {
///     println!("{} of {} tokens left", output.remaining, output.limit);
/// }
/// # Ok(())
/// # }
/// ```
///
/// [headers]: <https://platform.claude.com/docs/en/api/overview#response-headers>
/// [`Message::meta`]: crate::response::Message::meta
/// [`Stream::meta`]: crate::Stream::meta
/// [`TokenCount::meta`]: crate::response::TokenCount::meta
/// [`AnthropicError::meta`]: crate::client::AnthropicError::meta
/// [`Client::get_raw`]: crate::Client
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ResponseMeta"))]
#[non_exhaustive]
pub struct Meta {
    /// The unique id (`req_…`) of the request, which Anthropic's support
    /// asks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<Cow<'static, str>>,
    /// The organization the request's credential belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<Cow<'static, str>>,
    /// The workspace the request ran in, the default one included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    /// What is left of the rate limits the request counted against.
    #[serde(default)]
    pub rate_limits: RateLimits,
}

impl Meta {
    /// Leave out every id that quotes a secret that was `sent`: none is one.
    pub(crate) fn leave_out(&mut self, sent: &crate::key::Sent) {
        let quoted = || Cow::Borrowed(crate::key::Sent::QUOTED);
        for id in [&mut self.request_id, &mut self.organization_id] {
            if id.as_ref().is_some_and(|id| sent.is_in(id)) {
                *id = Some(quoted());
            }
        }
        let workspace = self.workspace_id.as_ref();
        if workspace.is_some_and(|id| sent.is_in(id.as_str())) {
            self.workspace_id = Some(quoted().into());
        }
    }

    /// Set the [`request_id`](Self::request_id).
    pub fn request_id(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        self.request_id = Some(id.into());
        self
    }

    /// Set the [`organization_id`](Self::organization_id).
    pub fn organization_id(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        self.organization_id = Some(id.into());
        self
    }

    /// Set the [`workspace_id`](Self::workspace_id).
    pub fn workspace_id(mut self, id: impl Into<WorkspaceId>) -> Self {
        self.workspace_id = Some(id.into());
        self
    }

    /// Set the [`rate_limits`](Self::rate_limits).
    pub fn rate_limits(mut self, limits: RateLimits) -> Self {
        self.rate_limits = limits;
        self
    }
}

/// From the headers of any response of the API, e.g. one from
/// [`Client::get_raw`](crate::Client).
impl From<&HeaderMap> for Meta {
    fn from(headers: &HeaderMap) -> Self {
        let text = |name| {
            let text = headers.get(name)?.to_str().ok().map(str::to_owned);
            // Not its value, which could quote the credential.
            #[cfg(feature = "log")]
            if text.is_none() {
                log::warn!("Ignored header `{name}`: it is not text");
            }
            text
        };
        Self {
            request_id: text("request-id").map(Cow::Owned),
            organization_id: text("anthropic-organization-id").map(Cow::Owned),
            workspace_id: text("anthropic-workspace-id").map(WorkspaceId::from),
            rate_limits: headers.into(),
        }
    }
}

/// How much of each [rate limit] is left, as of the response. A limit that
/// did not apply to the request is `None`: a token count is under none of
/// them, and a request in [fast mode] counts against the `fast` ones in
/// place of the standard token limits.
///
/// [rate limit]: <https://platform.claude.com/docs/en/api/rate-limits#response-headers>
/// [fast mode]: <https://platform.claude.com/docs/en/build-with-claude/fast-mode#rate-limits>
#[derive(
    Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RateLimits {
    /// Requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<RateLimit>,
    /// Input and output tokens together, by whichever limit is the most
    /// restrictive now (the workspace's, say).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<RateLimit>,
    /// Input tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<RateLimit>,
    /// Output tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<RateLimit>,
    /// Input tokens in [fast mode](crate::prompt::Speed::Fast).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_input_tokens: Option<RateLimit>,
    /// Output tokens in [fast mode](crate::prompt::Speed::Fast).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_output_tokens: Option<RateLimit>,
    /// Input tokens of a [Priority Tier] commitment, which is no longer sold.
    ///
    /// [Priority Tier]: <https://platform.claude.com/docs/en/api/service-tiers>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_input_tokens: Option<RateLimit>,
    /// Output tokens of a [Priority Tier] commitment, which is no longer
    /// sold.
    ///
    /// [Priority Tier]: <https://platform.claude.com/docs/en/api/service-tiers>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_output_tokens: Option<RateLimit>,
}

/// A setter per limit, for tests and mocks.
macro_rules! setters {
    ($($limit:ident),* $(,)?) => {
        impl RateLimits {
            $(
                #[doc = concat!(
                    "Set [`", stringify!($limit),
                    "`](Self#structfield.", stringify!($limit), ")."
                )]
                pub fn $limit(mut self, limit: RateLimit) -> Self {
                    self.$limit = Some(limit);
                    self
                }
            )*
        }
    };
}

setters![
    requests,
    tokens,
    input_tokens,
    output_tokens,
    fast_input_tokens,
    fast_output_tokens,
    priority_input_tokens,
    priority_output_tokens,
];

impl From<&HeaderMap> for RateLimits {
    fn from(headers: &HeaderMap) -> Self {
        let limit = |family| RateLimit::from_headers(headers, family);
        Self {
            requests: limit("ratelimit-requests"),
            tokens: limit("ratelimit-tokens"),
            input_tokens: limit("ratelimit-input-tokens"),
            output_tokens: limit("ratelimit-output-tokens"),
            fast_input_tokens: limit("fast-input-tokens"),
            fast_output_tokens: limit("fast-output-tokens"),
            priority_input_tokens: limit("priority-input-tokens"),
            priority_output_tokens: limit("priority-output-tokens"),
        }
    }
}

/// One of the [`RateLimits`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RateLimit {
    /// The most the limit allows.
    pub limit: u64,
    /// What is left of it. Tokens are rounded to the nearest thousand.
    pub remaining: u64,
    /// When it will be whole again. It refills all the while, so some of it
    /// is back sooner.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "crate::json_schema::DateTime")
    )]
    #[serde(with = "crate::timestamp")]
    pub reset: SystemTime,
}

impl RateLimit {
    /// A limit with this much `remaining` until its `reset`, for tests and
    /// mocks.
    pub fn new(
        limit: u64,
        remaining: u64,
        reset: impl Into<SystemTime>,
    ) -> Self {
        Self {
            limit,
            remaining,
            reset: reset.into(),
        }
    }

    /// The three `anthropic-{family}-…` headers, or `None` if they are not
    /// all there. Never an error: the message they came with is paid for.
    fn from_headers(headers: &HeaderMap, family: &str) -> Option<Self> {
        let [limit, remaining, reset] = ["limit", "remaining", "reset"]
            .map(|part| headers.get(format!("anthropic-{family}-{part}")));
        let text = |value: Option<&HeaderValue>| {
            Some(value?.to_str().ok()?.to_owned())
        };
        let parsed = (|| {
            Some(Self {
                limit: text(limit)?.parse().ok()?,
                remaining: text(remaining)?.parse().ok()?,
                reset: crate::timestamp::parse(&text(reset)?).ok()?,
            })
        })();

        #[cfg(feature = "log")]
        if parsed.is_none() && limit.or(remaining).or(reset).is_some() {
            // Nor their values: see `Meta::from`.
            let [limit, remaining, reset] = [limit, remaining, reset]
                .map(|part| if part.is_some() { "sent" } else { "none" });
            log::warn!(
                "Ignored rate limit headers `anthropic-{family}-*`: not all \
                 are there and can be read (limit: {limit}, remaining: \
                 {remaining}, reset: {reset})"
            );
        }

        parsed
    }
}

/// The [`Meta`] a response carries beside its body: skipped by serde, and
/// equal to any other, so that a message equals its own round trip. Boxed to
/// keep the message small.
#[derive(Clone, Default)]
pub(crate) struct Attached(Option<Box<Meta>>);

impl Attached {
    /// The metadata, or the empty one.
    pub(crate) fn get(&self) -> &Meta {
        static EMPTY: Meta = Meta {
            request_id: None,
            organization_id: None,
            workspace_id: None,
            rate_limits: RateLimits {
                requests: None,
                tokens: None,
                input_tokens: None,
                output_tokens: None,
                fast_input_tokens: None,
                fast_output_tokens: None,
                priority_input_tokens: None,
                priority_output_tokens: None,
            },
        };
        self.0.as_deref().unwrap_or(&EMPTY)
    }
}

impl From<Meta> for Attached {
    fn from(meta: Meta) -> Self {
        Self(Some(Box::new(meta)))
    }
}

impl PartialEq for Attached {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Attached {}

impl std::fmt::Debug for Attached {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A captured `*.headers` fixture: `name: value` lines.
    fn headers(fixture: &str) -> HeaderMap {
        fixture
            .lines()
            .map(|line| line.split_once(": ").unwrap())
            .map(|(name, value)| {
                (
                    reqwest::header::HeaderName::try_from(name).unwrap(),
                    value.try_into().unwrap(),
                )
            })
            .collect()
    }

    fn at(time: &str) -> SystemTime {
        crate::timestamp::parse(time).unwrap()
    }

    #[test]
    fn a_message_says_what_is_left_of_the_standard_limits() {
        let headers =
            headers(include_str!("../../test/data/headers/message.headers"));
        let reset = at("2026-12-23T20:04:12Z");
        let expected = Meta::default()
            .request_id("req_011CZkZCu8hGbp5mYRQgUmz9")
            .organization_id("00000000-0000-0000-0000-000000000000")
            .workspace_id("wrkspc_01AbCdEfGhJkLmNpQrStUvWx")
            .rate_limits(
                RateLimits::default()
                    .requests(RateLimit::new(
                        50,
                        49,
                        at("2026-12-23T20:04:11Z"),
                    ))
                    .tokens(RateLimit::new(60_000, 60_000, reset))
                    .input_tokens(RateLimit::new(50_000, 50_000, reset))
                    .output_tokens(RateLimit::new(10_000, 10_000, reset)),
            );
        assert_eq!(Meta::from(&headers), expected);
    }

    /// Fast mode replaces the token limits; it does not add to them.
    #[test]
    fn a_fast_message_counts_against_the_fast_limits() {
        let headers =
            headers(include_str!("../../test/data/headers/fast.headers"));
        let limits = Meta::from(&headers).rate_limits;
        assert_eq!(limits.fast_input_tokens.unwrap().limit, 20_000);
        assert_eq!(limits.fast_output_tokens.unwrap().remaining, 4_000);
        assert!(limits.requests.is_some());
        assert_eq!(limits.tokens, None);
        assert_eq!(limits.input_tokens, None);
        assert_eq!(limits.output_tokens, None);
    }

    /// The Priority Tier headers, from the docs' own example.
    #[test]
    fn the_priority_limits_are_read() {
        let headers = headers(
            "anthropic-priority-input-tokens-limit: 10000\n\
             anthropic-priority-input-tokens-remaining: 9618\n\
             anthropic-priority-input-tokens-reset: 2025-01-12T23:11:59Z\n\
             anthropic-priority-output-tokens-limit: 10000\n\
             anthropic-priority-output-tokens-remaining: 6000\n\
             anthropic-priority-output-tokens-reset: 2025-01-12T23:12:21Z",
        );
        assert_eq!(
            RateLimits::from(&headers),
            RateLimits::default()
                .priority_input_tokens(RateLimit::new(
                    10_000,
                    9_618,
                    at("2025-01-12T23:11:59Z"),
                ))
                .priority_output_tokens(RateLimit::new(
                    10_000,
                    6_000,
                    at("2025-01-12T23:12:21Z"),
                ))
        );
    }

    /// A limit that is not whole is no limit, and takes nothing else down.
    #[test]
    fn a_malformed_limit_is_none() {
        let headers = headers(
            "request-id: req_1\n\
             anthropic-ratelimit-requests-limit: many\n\
             anthropic-ratelimit-requests-remaining: 1\n\
             anthropic-ratelimit-requests-reset: 2025-01-12T23:11:59Z\n\
             anthropic-ratelimit-tokens-limit: 1",
        );
        let expected = Meta::default().request_id("req_1");
        assert_eq!(Meta::from(&headers), expected);
    }

    #[test]
    fn meta_round_trips() {
        let headers =
            headers(include_str!("../../test/data/headers/message.headers"));
        let meta = Meta::from(&headers);
        let json = serde_json::to_string(&meta).unwrap();
        assert_eq!(serde_json::from_str::<Meta>(&json).unwrap(), meta);
    }
}
