use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use super::TokenCounts;
use crate::model::Model;

/// The usage of one attempt or sampling step of a request, in
/// [`Usage::iterations`]. The last [`Message`](IterationKind::Message) or
/// [`FallbackMessage`](IterationKind::FallbackMessage) one tells how long the
/// context is now.
///
/// Models are priced apart, so with [fallbacks] this is the [record to bill
/// by].
///
/// [`Usage::iterations`]: super::Usage::iterations
/// [fallbacks]: crate::Prompt::fallbacks
/// [record to bill by]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/server-side-fallback/pricing#how-usage-is-counted>
#[derive(
    Clone,
    Debug,
    Serialize,
    Deserialize,
    derive_more::Deref,
    derive_more::DerefMut,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Iteration {
    /// What ran.
    #[serde(rename = "type")]
    pub kind: IterationKind,
    /// The model that ran. The docs promise it for every attempt of a
    /// fallback; it is `null` when the requested model alone ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<Model>,
    /// The tokens it used, which this dereferences to.
    #[serde(flatten)]
    #[deref]
    #[deref_mut]
    pub counts: TokenCounts,
}

impl Iteration {
    /// A step that used these tokens, for providers (see
    /// [`Message::builder`](super::Message::builder)) and tests.
    pub fn new(kind: IterationKind, counts: TokenCounts) -> Self {
        Self {
            kind,
            model: None,
            counts,
        }
    }

    /// Set the [`model`](Self#structfield.model) that ran.
    pub fn model(mut self, model: impl Into<Model>) -> Self {
        self.model = Some(model.into());
        self
    }
}

/// What an [`Iteration`] ran.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IterationKind {
    /// The requested model, or a fallback model that declined.
    Message,
    /// The fallback model that produced the returned message.
    FallbackMessage,
    /// The conversation was [compacted](crate::prompt::context). Not in the
    /// top-level counts.
    Compaction,
    /// The advisor tool's model. Not in the top-level counts.
    AdvisorMessage,
    /// A kind this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}
