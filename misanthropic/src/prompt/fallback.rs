//! [`Fallbacks`]: [server-side fallback], where the API retries a refused
//! request on another model inside the same call. And [`FallbackCredit`]: what
//! a retry of your own on another model gets back.
//!
//! [server-side fallback]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/server-side-fallback>

use std::borrow::Cow;

use serde::{Deserialize, Deserializer, Serialize};

use super::{Effort, OutputConfig, Speed, Thinking};
use crate::{model::Model, response::RefusalCategory};

/// Which models may answer when the requested one refuses, set with
/// [`Prompt::fallbacks`]. Needs [`Beta::ServerSideFallback`].
///
/// A list of models converts to [`Models`](Self::Models):
///
/// ```
/// use misanthropic::{Id, Prompt, prompt::{Effort, Fallback, Fallbacks}};
///
/// let prompt = Prompt::user("Hi.").fallbacks(Fallbacks::Default);
/// let prompt = Prompt::user("Hi.").fallbacks([Id::Opus5, Id::Opus48]);
/// let prompt = Prompt::user("Hi.")
///     .fallbacks([Fallback::new(Id::Opus48).effort(Effort::Low)]);
/// ```
///
/// Only a [`Refusal`] falls back: a rate limit, overload or server error is
/// returned as usual. Not accepted in a batch, and [`Client::count_tokens`]
/// leaves it out.
///
/// [`Prompt::fallbacks`]: crate::Prompt::fallbacks
/// [`Beta::ServerSideFallback`]: crate::Beta::ServerSideFallback
/// [`Refusal`]: crate::response::StopReason::Refusal
/// [`Client::count_tokens`]: crate::Client::count_tokens
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Fallbacks {
    /// The model Anthropic recommends for the refusal's [category]. A
    /// category with none stays refused.
    ///
    /// [category]: RefusalCategory
    Default,
    /// These, in order, until one answers: one to three, each one of the
    /// requested model's [permitted fallback models].
    ///
    /// [permitted fallback models]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/reference/fallback-models#permitted-fallback-models>
    #[serde(untagged)]
    Models(Vec<Fallback>),
}

impl<I> From<I> for Fallbacks
where
    I: IntoIterator,
    I::Item: Into<Fallback>,
{
    fn from(models: I) -> Self {
        Self::Models(models.into_iter().map(Into::into).collect())
    }
}

/// One model of [`Fallbacks::Models`], with the [settings] its attempt runs
/// with. A setting left alone is the request's own where the model supports
/// it. One set to `None` is the model's default:
///
/// ```
/// use misanthropic::{Id, prompt::Fallback};
///
/// let fallback = Fallback::new(Id::Opus48).thinking(None);
/// ```
///
/// [settings]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/server-side-fallback/requests#settings-for-each-attempt>
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Fallback {
    /// The model to retry on.
    pub model: Model,
    /// Limits this attempt's own output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// `Some(None)` is the model's default, sent as `null`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub thinking: Option<Option<Thinking>>,
    /// Combined with the request's field by field. `Some(None)`, sent as
    /// `null`, is no format and the model's default effort. One field alone
    /// can't be cleared: a `null` in the object reads as a field left out,
    /// which is the request's, and is sent as one.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub output_config: Option<Option<OutputConfig>>,
    /// `Some(None)` is [`Speed::Standard`], sent as `null`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub speed: Option<Option<Speed>>,
}

/// A field that is there, `null` or not: serde alone reads `null` as absent.
fn present<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

impl Fallback {
    /// Retry on `model` with the request's settings.
    pub fn new(model: impl Into<Model>) -> Self {
        Self {
            model: model.into(),
            max_tokens: None,
            thinking: None,
            output_config: None,
            speed: None,
        }
    }

    /// Limit the attempt's output, in place of [`Prompt::max_tokens`].
    ///
    /// [`Prompt::max_tokens`]: crate::Prompt::max_tokens
    pub fn max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }

    /// Set the attempt's [`Thinking`], or `None` for the model's default.
    pub fn thinking(mut self, thinking: impl Into<Option<Thinking>>) -> Self {
        self.thinking = Some(thinking.into());
        self
    }

    /// Set the attempt's [`OutputConfig`], or `None` for no format at the
    /// model's default effort.
    pub fn output_config(
        mut self,
        config: impl Into<Option<OutputConfig>>,
    ) -> Self {
        self.output_config = Some(config.into());
        self
    }

    /// Set the attempt's [`Effort`], keeping the rest of its
    /// [`output_config`](Self::output_config).
    pub fn effort(mut self, effort: Effort) -> Self {
        self.output_config
            .get_or_insert_default()
            .get_or_insert_default()
            .effort = Some(effort);
        self
    }

    /// Set the attempt's [`Speed`], or `None` for [`Speed::Standard`].
    pub fn speed(mut self, speed: impl Into<Option<Speed>>) -> Self {
        self.speed = Some(speed.into());
        self
    }
}

impl<M> From<M> for Fallback
where
    M: Into<Model>,
{
    fn from(model: M) -> Self {
        Self::new(model)
    }
}

/// The token of a refusal, and how to [redeem] it: the retry that carries it
/// is billed as if the conversation had been on its model all along. Set with
/// [`Prompt::fallback_credit_token`]. Needs [`Beta::FallbackCredit`].
///
/// The token is as good as a credential for its 5 minutes. [`Debug`] shows
/// only its length and the crate's logs leave it out, but a serialized [`Prompt`] holds it in
/// the clear: [clear it] before saving one.
///
/// [`Prompt`]: crate::Prompt
/// [clear it]: crate::Prompt#structfield.fallback_credit_token
/// [redeem]: <https://platform.claude.com/docs/en/build-with-claude/fallback-credit/redemption>
/// [`Prompt::fallback_credit_token`]: crate::Prompt::fallback_credit_token
/// [`Beta::FallbackCredit`]: crate::Beta::FallbackCredit
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(from = "CreditRepr", into = "CreditRepr")]
#[non_exhaustive]
pub struct FallbackCredit {
    /// The refusal's [`fallback_credit_token`].
    ///
    /// [`fallback_credit_token`]: crate::response::StopDetails::fallback_credit_token
    pub token: Cow<'static, str>,
    /// What to do if it can't be redeemed. The API's default is
    /// [`Strict`](RedemptionMode::Strict).
    pub mode: Option<RedemptionMode>,
}

/// On the wire: the bare token, or an object when there is a mode.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "FallbackCredit"))]
#[serde(untagged)]
enum CreditRepr {
    /// The token alone.
    Token(Cow<'static, str>),
    /// The token and how to redeem it.
    WithMode {
        /// The token.
        token: Cow<'static, str>,
        /// What to do if it can't be redeemed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<RedemptionMode>,
    },
}

impl From<FallbackCredit> for CreditRepr {
    fn from(FallbackCredit { token, mode }: FallbackCredit) -> Self {
        match mode {
            None => Self::Token(token),
            mode => Self::WithMode { token, mode },
        }
    }
}

impl From<CreditRepr> for FallbackCredit {
    fn from(repr: CreditRepr) -> Self {
        match repr {
            CreditRepr::Token(token) => token.into(),
            CreditRepr::WithMode { token, mode } => Self { token, mode },
        }
    }
}

impl<T> From<T> for FallbackCredit
where
    T: Into<Cow<'static, str>>,
{
    fn from(token: T) -> Self {
        Self {
            token: token.into(),
            mode: None,
        }
    }
}

impl FallbackCredit {
    /// Serve the retry even if the token can't be redeemed, at the normal
    /// price: [`RedemptionMode::BestEffort`].
    pub fn best_effort(self) -> Self {
        self.mode(RedemptionMode::BestEffort)
    }

    /// Set what to do if the token can't be redeemed.
    pub fn mode(mut self, mode: RedemptionMode) -> Self {
        self.mode = Some(mode);
        self
    }
}

impl std::fmt::Debug for FallbackCredit {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("FallbackCredit")
            .field("token", &format_args!("<{} bytes>", self.token.len()))
            .field("mode", &self.mode)
            .finish()
    }
}

/// What the API does with a retry whose [`FallbackCredit`] can't be redeemed.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RedemptionMode {
    /// Refuse it, unbilled: a 400, or a 529 when redemption is unavailable.
    Strict,
    /// Serve it at the normal price, and say why in
    /// [`Usage::fallback_credit`]. A malformed token is still a 400, and so
    /// is one for a continued response on a model that takes no prefill.
    ///
    /// [`Usage::fallback_credit`]: crate::response::Usage::fallback_credit
    BestEffort,
    /// Any other, by its wire name.
    #[serde(untagged)]
    Custom(Cow<'static, str>),
}

/// One side of a handover: the model that declined or the one that took
/// over. See [`Block::Fallback`](super::message::Block::Fallback).
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FallbackInfo {
    /// The model.
    pub model: Model,
}

impl FallbackInfo {
    /// This `model`.
    pub fn new(model: impl Into<Model>) -> Self {
        Self {
            model: model.into(),
        }
    }
}

/// Why one model handed over to the next. See
/// [`Block::Fallback`](super::message::Block::Fallback).
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FallbackTrigger {
    /// It refused.
    #[non_exhaustive]
    Refusal {
        /// What for, as in [`StopDetails::category`]. `None` when it maps to
        /// no named category.
        ///
        /// [`StopDetails::category`]: crate::response::StopDetails::category
        category: Option<RefusalCategory>,
    },
    /// A trigger this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

impl FallbackTrigger {
    /// A [`Refusal`](Self::Refusal), of this category if any.
    pub fn refusal(category: impl Into<Option<RefusalCategory>>) -> Self {
        Self::Refusal {
            category: category.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Id, Prompt};

    /// Literal wire JSON, so that a change to the shape is a change here.
    fn sends(fallbacks: impl Into<Fallbacks>, wire: &str) {
        let prompt = Prompt::user("Hi.").fallbacks(fallbacks);
        let json = serde_json::to_value(&prompt).unwrap();
        let wire: serde_json::Value = serde_json::from_str(wire).unwrap();
        assert_eq!(json["fallbacks"], wire);
        let back: Prompt = serde_json::from_value(json).unwrap();
        assert_eq!(back, prompt);
    }

    #[test]
    fn request_shapes() {
        sends(Fallbacks::Default, r#""default""#);
        sends(
            [Id::Opus5, Id::Opus48],
            r#"[{"model":"claude-opus-5"},{"model":"claude-opus-4-8"}]"#,
        );
        sends(vec!["some-model"], r#"[{"model":"some-model"}]"#);
        // Accepted live (Sonnet 5.5, 2026-12-23), nulls and all.
        sends(
            [Fallback::new(Id::Sonnet5)
                .max_tokens(10)
                .thinking(None)
                .effort(Effort::Low)
                .speed(None)],
            r#"[{"model":"claude-sonnet-5","max_tokens":10,"thinking":null,
                 "output_config":{"effort":"low"},"speed":null}]"#,
        );
        sends(
            [Fallback::new(Id::Opus5)
                .thinking(Thinking::adaptive())
                .output_config(None)
                .speed(Speed::Fast)],
            r#"[{"model":"claude-opus-5","thinking":{"type":"adaptive"},
                 "output_config":null,"speed":"fast"}]"#,
        );
    }

    /// The bodies the API answered with "invalid or malformed" rather than
    /// "Extra inputs are not permitted" (Opus 4.8, 2026-12-23).
    #[test]
    fn credit_token_shapes() {
        for (credit, wire) in [
            (FallbackCredit::from("fct_synthetic"), r#""fct_synthetic""#),
            (
                FallbackCredit::from("fct_synthetic").best_effort(),
                r#"{"token":"fct_synthetic","mode":"best_effort"}"#,
            ),
            (
                FallbackCredit::from("fct_synthetic")
                    .mode(RedemptionMode::Custom("new".into())),
                r#"{"token":"fct_synthetic","mode":"new"}"#,
            ),
        ] {
            let prompt =
                Prompt::user("Hi.").fallback_credit_token(credit.clone());
            let json = serde_json::to_value(&prompt).unwrap();
            let wire: serde_json::Value = serde_json::from_str(wire).unwrap();
            assert_eq!(json["fallback_credit_token"], wire);
            let back: Prompt = serde_json::from_value(json).unwrap();
            assert_eq!(back, prompt);
            // Not in a log, by either way.
            assert!(!format!("{credit:?}{prompt:?}").contains("synthetic"));
        }
        // An object without a mode means what the bare token does.
        let bare: FallbackCredit =
            serde_json::from_str(r#"{"token":"t"}"#).unwrap();
        assert_eq!(bare, "t".into());
    }

    #[test]
    fn unset_is_not_sent() {
        let json = serde_json::to_value(Prompt::user("Hi.")).unwrap();
        assert!(json.get("fallbacks").is_none());
    }

    #[test]
    fn unknown_trigger_round_trips() {
        let trigger: FallbackTrigger =
            crate::utils::roundtrip(r#"{"type":"overload","after":3}"#);
        assert!(matches!(trigger, FallbackTrigger::Other(_)));
        let trigger: FallbackTrigger = crate::utils::roundtrip(
            r#"{"type":"refusal","category":"a_new_one"}"#,
        );
        let FallbackTrigger::Refusal { category } = trigger else {
            panic!("{trigger:?}");
        };
        assert_eq!(category, Some("a_new_one".into()));
    }
}
