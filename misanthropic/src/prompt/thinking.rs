//! Anthropic native [`Thinking`] support, not to be confused with the `cot`
//! feature which works with all models.
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

/// Extended thinking configuration, set on a [`Prompt`] via
/// [`Prompt::thinking`].
///
/// ```
/// use misanthropic::{Prompt, prompt::{Thinking, ThinkingDisplay}};
///
/// let prompt = Prompt::user("Plan a no-downtime move of a 2 TB table.")
///     .stream()
///     .thinking(Thinking::adaptive().display(ThinkingDisplay::Titles));
/// ```
///
/// Use [`Adaptive`] on Claude 4.6 and later. The fixed-budget [`Enabled`] is
/// for the models before that, which reject [`Adaptive`] (Haiku 4.5 and Opus
/// 4.5, say). It is deprecated on Claude 4.6 and rejected by 4.7 and later.
/// With no setting at all, Claude 5 and later still think.
///
/// [`Prompt`]: crate::Prompt
/// [`Prompt::thinking`]: crate::Prompt::thinking
/// [`Adaptive`]: Self::Adaptive
/// [`Enabled`]: Self::Enabled
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "type", rename_all = "lowercase")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Thinking {
    /// The model decides when and how much to think per request. For Claude
    /// 4.6 and later: older models answer with a 400. Interleaved thinking
    /// between tool calls is enabled automatically.
    #[non_exhaustive]
    Adaptive {
        /// How thinking content is returned. `None` uses the model default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display: Option<Display>,
        /// What the API does with thinking blocks that no longer fit the
        /// conversation. `None` uses the model default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block_binding: Option<BlockBinding>,
    },
    /// Fixed token budget, the only thinking of the models before Claude 4.6
    /// (from Sonnet 3.7 on). Deprecated on Claude 4.6, where [`Adaptive`]
    /// works too, and rejected by 4.7 and later.
    ///
    /// [`Adaptive`]: Self::Adaptive
    #[non_exhaustive]
    Enabled {
        /// Maximum tokens for internal reasoning. At least 1024, and normally
        /// less than `max_tokens` (it may exceed it with interleaved
        /// thinking).
        budget_tokens: NonZeroU32,
        /// How thinking content is returned. `None` uses the model default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display: Option<Display>,
        /// What the API does with thinking blocks that no longer fit the
        /// conversation. `None` uses the model default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block_binding: Option<BlockBinding>,
    },
    /// Extended thinking explicitly disabled. Models that always think reject
    /// it, Opus 5 and Haiku 5.5 take it at [`Effort::High`] or below, and
    /// Sonnet 5.5 takes [`BetweenTools`](Self::BetweenTools) instead: see
    /// [turning off thinking].
    ///
    /// [turning off thinking]: <https://platform.claude.com/docs/en/build-with-claude/thinking/turn-off>
    /// [`Effort::High`]: crate::prompt::Effort::High
    Disabled,
    /// No thinking up front; the short [progress updates] written between
    /// tool calls still arrive as thinking blocks. Only for Sonnet 5.5, in
    /// place of [`Disabled`](Self::Disabled), at [`Effort::High`] or below;
    /// [`ThinkingSupport::types`] says whether a model takes it.
    ///
    /// [progress updates]: <https://platform.claude.com/docs/en/build-with-claude/thinking/progress-updates>
    /// [`Effort::High`]: crate::prompt::Effort::High
    /// [`ThinkingSupport::types`]: crate::model::ThinkingSupport::types
    #[serde(rename = "between_tools")]
    BetweenTools,
}

impl Thinking {
    /// [`Adaptive`] thinking with the model's default [`Display`].
    ///
    /// [`Adaptive`]: Self::Adaptive
    pub const fn adaptive() -> Self {
        Self::Adaptive {
            display: None,
            block_binding: None,
        }
    }

    /// [`Enabled`] thinking with a fixed token budget and the model's default
    /// [`Display`]. Prefer [`Self::adaptive`] on current models.
    ///
    /// [`Enabled`]: Self::Enabled
    pub const fn enabled(budget_tokens: NonZeroU32) -> Self {
        Self::Enabled {
            budget_tokens,
            display: None,
            block_binding: None,
        }
    }

    /// Set how thinking is returned. Without thinking there is nothing to
    /// return, and the API rejects the setting, so on a mode without it
    /// ([`Disabled`](Self::Disabled)) this changes nothing.
    pub const fn display(mut self, display: Display) -> Self {
        if let Self::Adaptive { display: slot, .. }
        | Self::Enabled { display: slot, .. } = &mut self
        {
            *slot = Some(display);
        }
        self
    }

    /// Set what the API does with a thinking block, sent back from an earlier
    /// turn, that no longer fits the conversation. Needs
    /// [`Beta::ThinkingBindingControls`]. Like [`display`](Self::display), it
    /// changes nothing on a mode without thinking.
    ///
    /// ```
    /// use misanthropic::prompt::{PrefixMismatchBehavior, Thinking};
    ///
    /// let thinking = Thinking::adaptive()
    ///     .block_binding(PrefixMismatchBehavior::DropBlock);
    /// ```
    ///
    /// [`Beta::ThinkingBindingControls`]: crate::Beta::ThinkingBindingControls
    pub fn block_binding(mut self, binding: impl Into<BlockBinding>) -> Self {
        if let Self::Adaptive {
            block_binding: slot,
            ..
        }
        | Self::Enabled {
            block_binding: slot,
            ..
        } = &mut self
        {
            *slot = Some(binding.into());
        }
        self
    }
}

/// Controls for [preserved thinking], set with [`Thinking::block_binding`].
/// What the API did is in the response's [`input_transformations`].
///
/// [preserved thinking]: <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
/// [`input_transformations`]: crate::response::Message::input_transformations
#[derive(
    Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BlockBinding {
    /// What happens to a block that fails the [prefix check]. `None` leaves
    /// it to the model: newer ones reject the request, older ones may let
    /// the block through.
    ///
    /// [prefix check]: <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_mismatch_behavior: Option<PrefixMismatchBehavior>,
}

impl From<PrefixMismatchBehavior> for BlockBinding {
    fn from(behavior: PrefixMismatchBehavior) -> Self {
        Self {
            prefix_mismatch_behavior: Some(behavior),
        }
    }
}

/// What the API does with a thinking block that fails the [prefix check]:
/// `system`, `tools` or an earlier message changed after the model wrote it.
///
/// [prefix check]: <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks>
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum PrefixMismatchBehavior {
    /// Reject the request with a 400 naming the first such block.
    Error,
    /// Leave such blocks out, unbilled, and answer. The model then works
    /// without that reasoning, and the cache misses from there on.
    DropBlock,
}

/// How thinking content is returned in the response, set on [`Thinking`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ThinkingDisplay"))]
#[non_exhaustive]
pub enum Display {
    /// Summarized thinking text. Default before Claude 4.7. Billed for the full
    /// thinking tokens, not the summary.
    Summarized,
    /// Empty thinking with an encrypted signature for multi-turn continuity.
    /// Default on Claude 4.7 and later.
    Omitted,
    /// Text only in the blocks that are [progress updates]: short notes for
    /// the user, each right before a tool call. Reasoning stays empty. Needs
    /// [`Beta::ThinkingDisplayUpdates`].
    ///
    /// [progress updates]: <https://platform.claude.com/docs/en/build-with-claude/thinking/progress-updates>
    /// [`Beta::ThinkingDisplayUpdates`]: crate::Beta::ThinkingDisplayUpdates
    Updates,
    /// Short [titles] of what the model is working on, in place of the
    /// summary: each is one thinking delta ending in a newline, among empty
    /// ones. Only when [streaming](crate::Prompt::stream); otherwise the
    /// same as [`Omitted`](Self::Omitted). Needs
    /// [`Beta::ThinkingDisplayTitles`].
    ///
    /// [titles]: <https://platform.claude.com/docs/en/build-with-claude/thinking/titles>
    /// [`Beta::ThinkingDisplayTitles`]: crate::Beta::ThinkingDisplayTitles
    Titles,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_round_trip() {
        let json = serde_json::to_value(Thinking::adaptive()).unwrap();
        assert_eq!(json, serde_json::json!({"type": "adaptive"}));
        assert_eq!(
            serde_json::from_value::<Thinking>(json).unwrap(),
            Thinking::adaptive()
        );
    }

    #[test]
    fn enabled_round_trip() {
        let thinking = Thinking::enabled(1024.try_into().unwrap());
        let json = serde_json::to_value(thinking).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "enabled", "budget_tokens": 1024})
        );
        assert_eq!(serde_json::from_value::<Thinking>(json).unwrap(), thinking);
    }

    #[test]
    fn disabled_round_trip() {
        let json = serde_json::to_value(Thinking::Disabled).unwrap();
        assert_eq!(json, serde_json::json!({"type": "disabled"}));
        assert_eq!(
            serde_json::from_value::<Thinking>(json).unwrap(),
            Thinking::Disabled
        );
    }

    #[test]
    fn between_tools_round_trip() {
        let json = serde_json::to_value(Thinking::BetweenTools).unwrap();
        assert_eq!(json, serde_json::json!({"type": "between_tools"}));
        assert_eq!(
            serde_json::from_value::<Thinking>(json).unwrap(),
            Thinking::BetweenTools
        );
    }

    #[test]
    fn display_serializes_when_set() {
        for (display, wire) in [
            (Display::Summarized, "summarized"),
            (Display::Omitted, "omitted"),
            (Display::Updates, "updates"),
            (Display::Titles, "titles"),
        ] {
            let thinking = Thinking::adaptive().display(display);
            let json = serde_json::to_value(thinking).unwrap();
            assert_eq!(
                json,
                serde_json::json!({"type": "adaptive", "display": wire})
            );
            assert_eq!(
                serde_json::from_value::<Thinking>(json).unwrap(),
                thinking
            );
        }
    }

    /// Both settings reach either thinking mode, together, and neither
    /// reaches `disabled`, where the API answers a 400.
    #[test]
    fn settings_go_where_there_is_thinking() {
        let set = |thinking: Thinking| {
            thinking
                .display(Display::Omitted)
                .block_binding(PrefixMismatchBehavior::DropBlock)
        };
        let enabled = Thinking::enabled(1024.try_into().unwrap());
        for thinking in [Thinking::adaptive(), enabled] {
            let mut expected = serde_json::to_value(thinking).unwrap();
            expected["display"] = "omitted".into();
            expected["block_binding"] =
                serde_json::json!({"prefix_mismatch_behavior": "drop_block"});
            let json = serde_json::to_value(set(thinking)).unwrap();
            assert_eq!(json, expected);
            assert_eq!(
                serde_json::from_value::<Thinking>(json).unwrap(),
                set(thinking)
            );
        }
        assert_eq!(set(Thinking::Disabled), Thinking::Disabled);
    }
}
