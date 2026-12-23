//! What the API did with the thinking blocks a request sent back:
//! [`InputTransformation`].

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::prompt::BlockIndex;

/// One thinking block, sent back from an earlier turn, that failed a check:
/// dropped before the model saw it, or let through. Reported in
/// [`Message::input_transformations`] with
/// [`Beta::ThinkingBindingControls`]. See [preserved thinking].
///
/// ```
/// # use misanthropic::response::{BindingMismatch, Message};
/// /// Whether our own code changed the history under the model's thinking.
/// fn history_changed(response: &Message) -> bool {
///     response
///         .input_transformations
///         .iter()
///         .flatten()
///         .any(|entry| entry.reason() == Some(&BindingMismatch::Prefix))
/// }
/// ```
///
/// [`Message::input_transformations`]: crate::response::Message::input_transformations
/// [`Beta::ThinkingBindingControls`]: crate::Beta::ThinkingBindingControls
/// [preserved thinking]: <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
#[derive(Clone, Debug, Serialize, Deserialize, derive_more::From)]
#[serde(untagged)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum InputTransformation {
    /// An entry this crate recognizes.
    Known(KnownInputTransformation),
    /// One it doesn't yet, preserved verbatim so it round-trips. Anthropic
    /// says to ignore these.
    #[from(skip)]
    Other(serde_json::Value),
}

/// The recognized [`InputTransformation`]s, by the wire `type`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum KnownInputTransformation {
    /// The block was removed, unbilled. The model didn't see it.
    #[non_exhaustive]
    ThinkingDropped {
        /// Where the block was in the request, e.g. `messages.1.content.0`.
        path: Cow<'static, str>,
        /// The check it failed.
        reason: BindingMismatch,
    },
    /// The block was shown to the model, and billed, all the same.
    #[non_exhaustive]
    ThinkingMismatchAllowed {
        /// Where the block is in the request, e.g. `messages.1.content.0`.
        path: Cow<'static, str>,
        /// The check it failed.
        reason: BindingMismatch,
    },
}

impl KnownInputTransformation {
    /// The block at `path` (`messages.1.content.0`) was
    /// [dropped](Self::ThinkingDropped).
    pub fn thinking_dropped(
        path: impl Into<Cow<'static, str>>,
        reason: BindingMismatch,
    ) -> Self {
        Self::ThinkingDropped {
            path: path.into(),
            reason,
        }
    }

    /// The block at `path` (`messages.1.content.0`) was
    /// [let through](Self::ThinkingMismatchAllowed).
    pub fn thinking_mismatch_allowed(
        path: impl Into<Cow<'static, str>>,
        reason: BindingMismatch,
    ) -> Self {
        Self::ThinkingMismatchAllowed {
            path: path.into(),
            reason,
        }
    }
}

/// Which check a thinking block failed, in an [`InputTransformation`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum BindingMismatch {
    /// What came before the block has changed since the model wrote it. The
    /// caller's to fix: append to a conversation, never edit it.
    #[serde(rename = "prefix_binding_mismatch")]
    Prefix,
    /// It is from a model whose thinking this one may not read.
    #[serde(rename = "model_binding_mismatch")]
    Model,
    /// It was made under another organization.
    #[serde(rename = "organization_binding_mismatch")]
    Organization,
    /// It was made for another end user.
    #[serde(rename = "end_user_binding_mismatch")]
    EndUser,
    /// A check this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

impl InputTransformation {
    /// Where the block is in the request, as sent: `messages.1.content.0`.
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Known(
                KnownInputTransformation::ThinkingDropped { path, .. }
                | KnownInputTransformation::ThinkingMismatchAllowed {
                    path, ..
                },
            ) => Some(path),
            Self::Other(raw) => raw.get("path")?.as_str(),
        }
    }

    /// The [`path`](Self::path) as an index into the [`Prompt`] that was
    /// sent, for [`Prompt::get`].
    ///
    /// [`Prompt`]: crate::Prompt
    /// [`Prompt::get`]: crate::Prompt::get
    pub fn index(&self) -> Option<BlockIndex> {
        let (message, block) = self
            .path()?
            .strip_prefix("messages.")?
            .split_once(".content.")?;
        Some(BlockIndex::Message((
            message.parse().ok()?,
            block.parse().ok()?,
        )))
    }

    /// The check the block failed; `None` for an entry this crate doesn't
    /// recognize.
    pub fn reason(&self) -> Option<&BindingMismatch> {
        match self {
            Self::Known(
                KnownInputTransformation::ThinkingDropped { reason, .. }
                | KnownInputTransformation::ThinkingMismatchAllowed {
                    reason,
                    ..
                },
            ) => Some(reason),
            Self::Other(_) => None,
        }
    }

    /// Whether the model didn't see the block.
    pub fn is_dropped(&self) -> bool {
        matches!(
            self,
            Self::Known(KnownInputTransformation::ThinkingDropped { .. })
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Prompt, prompt::IndexRef, response::Message, utils::roundtrip,
    };

    /// Live (Haiku 5.5 and Sonnet 5, 2026-12-23): each response
    /// round-trips, and its one entry points at the request's thinking block.
    #[test]
    fn captured_transformations_point_at_the_block() {
        use BindingMismatch::*;
        let request: Prompt = serde_json::from_str(include_str!(
            "../../test/data/requests/binding_dropped.json"
        ))
        .unwrap();
        for (fixture, dropped, reason) in [
            (
                include_str!(
                    "../../test/data/controls/binding_dropped.response.json"
                ),
                true,
                Prefix,
            ),
            (
                include_str!(
                    "../../test/data/controls/binding_allowed.response.json"
                ),
                false,
                Prefix,
            ),
            (
                include_str!(
                    "../../test/data/controls/binding_other_model.response.json"
                ),
                true,
                Model,
            ),
        ] {
            let response: Message = roundtrip(fixture);
            let [entry] = &response.input_transformations.unwrap()[..] else {
                panic!("one entry");
            };
            assert_eq!(entry.is_dropped(), dropped);
            assert_eq!(entry.reason(), Some(&reason));
            let index = entry.index().unwrap();
            assert_eq!(index, BlockIndex::Message((1, 0)));
            let Some(IndexRef::Block(block)) = request.get(index.into()) else {
                panic!("no block at {index:?}");
            };
            assert!(block.is_thought());
        }
    }

    /// An entry or a reason from a later API doesn't fail the response.
    #[test]
    fn future_entries_round_trip() {
        let raw = r#"{"type":"image_shrunk","path":"messages.0.content.2"}"#;
        let entry: InputTransformation = roundtrip(raw);
        assert!(matches!(entry, InputTransformation::Other(_)));
        assert_eq!(entry.index(), Some(BlockIndex::Message((0, 2))));
        assert_eq!(entry.reason(), None);

        let raw = r#"{"type":"thinking_dropped","path":"elsewhere",
            "reason":"moon_phase_mismatch"}"#;
        let entry: InputTransformation = roundtrip(raw);
        assert!(entry.is_dropped());
        assert_eq!(entry.index(), None);
        assert_eq!(
            entry.reason(),
            Some(&BindingMismatch::Other("moon_phase_mismatch".into()))
        );
    }
}
