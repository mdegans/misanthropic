//! Server-side context management: [context editing] and [compaction].
//!
//! Two request fields, never both on one request:
//!
//! * [`Prompt::context_management`] holds [`ContextEdit`]s the API applies as
//!   it reads the request: [`ClearThinking`], [`ClearToolUses`] and
//!   [`Compact`]. The caller keeps the full history.
//! * [`Prompt::compaction`] asks for a summary *instead of* a reply. The
//!   caller swaps it in for the messages it summarizes.
//!
//! All of it is in beta: each type names the [`Beta`] flag it needs, on every
//! request that carries it.
//!
//! ```
//! use misanthropic::{Prompt, prompt::{ClearThinking, ClearToolUses}};
//! use misanthropic::prompt::context::Trigger;
//!
//! let prompt = Prompt::user("Which of these logs matter?")
//!     .context_management(
//!         ClearToolUses::default()
//!             .trigger(Trigger::input_tokens(30_000))
//!             .keep(5)
//!             .exclude_tools(["memory"]),
//!     )
//!     .add_context_edit(ClearThinking::default().keep(2));
//! ```
//!
//! # Prompt caching
//!
//! The crate's breakpoint placement and [`Prompt::check_cache`] need no
//! special care here: a [`Block::Compaction`] takes a marker like text does,
//! and markers on messages the API drops still count toward the limit and
//! the TTL order (probed 2026-12-23). What changes is what a marker is
//! worth:
//!
//! * An edit that clears something changes the prefix from there on, so the
//!   next request writes the cache again. [`ClearToolUses::clear_at_least`]
//!   makes that worth it. An edit that clears nothing leaves it as it is.
//! * A compaction replaces the messages, so markers on them stop hitting. A
//!   marker on [`Prompt::system`] keeps `tools` and `system` cached across
//!   it; one on the [`Block::Compaction`] caches the summary.
//! * An on-demand [`Compaction`] request reads the conversation's cache, if
//!   it is otherwise the same request.
//!
//! [context editing]: <https://platform.claude.com/docs/en/build-with-claude/context-editing>
//! [compaction]: <https://platform.claude.com/docs/en/build-with-claude/compaction>
//! [`Prompt::context_management`]: crate::Prompt::context_management
//! [`Prompt::compaction`]: crate::Prompt::compaction
//! [`Prompt::check_cache`]: crate::Prompt::check_cache
//! [`Prompt::system`]: crate::Prompt::system
//! [`Block::Compaction`]: crate::prompt::message::Block::Compaction
//! [`Beta`]: crate::beta::Beta

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// The [`ContextEdit`]s the API applies to a request, set with
/// [`Prompt::context_management`]. What they cleared is in the response's
/// [`context_management`].
///
/// [`Prompt::context_management`]: crate::Prompt::context_management
/// [`context_management`]: crate::response::Message::context_management
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(rename = "ContextManagementConfig")
)]
#[non_exhaustive]
pub struct ContextManagement {
    /// The edits, in the order they apply.
    #[serde(default)]
    pub edits: Vec<ContextEdit>,
}

impl ContextManagement {
    /// Add an edit, replacing one of the same strategy (the API takes one of
    /// each). [`ClearThinking`] goes first, where the API requires it.
    pub fn edit(mut self, edit: impl Into<ContextEdit>) -> Self {
        self.push(edit);
        self
    }

    /// [`Self::edit`] in place.
    pub fn push(&mut self, edit: impl Into<ContextEdit>) {
        let edit = edit.into();
        let same = |e: &&mut ContextEdit| e.strategy() == edit.strategy();
        if let Some(same) = self.edits.iter_mut().find(same) {
            *same = edit;
        } else if edit.clears_thinking() {
            self.edits.insert(0, edit);
        } else {
            self.edits.push(edit);
        }
    }
}

impl<T> From<T> for ContextManagement
where
    T: Into<ContextEdit>,
{
    fn from(edit: T) -> Self {
        Self::default().edit(edit)
    }
}

impl<T> FromIterator<T> for ContextManagement
where
    T: Into<ContextEdit>,
{
    fn from_iter<I: IntoIterator<Item = T>>(edits: I) -> Self {
        edits.into_iter().fold(Self::default(), Self::edit)
    }
}

/// One strategy of a [`ContextManagement`]. Its configuration converts into
/// it, so the builders take [`ClearToolUses`] and the others directly.
#[derive(Clone, Debug, Serialize, Deserialize, derive_more::From)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum ContextEdit {
    /// Clear the thinking of older turns.
    #[serde(rename = "clear_thinking_20251015")]
    ClearThinking(ClearThinking),
    /// Clear old tool results.
    #[serde(rename = "clear_tool_uses_20250919")]
    ClearToolUses(ClearToolUses),
    /// Summarize the conversation at a token threshold.
    #[serde(rename = "compact_20260112")]
    Compact(Compact),
    /// A strategy (or an option) this crate doesn't model, sent as it is.
    #[serde(untagged)]
    Other(serde_json::Value),
}

impl ContextEdit {
    /// The strategy's wire `type`, whether or not its options are modeled.
    fn strategy(&self) -> Option<&str> {
        match self {
            Self::ClearThinking(_) => Some("clear_thinking_20251015"),
            Self::ClearToolUses(_) => Some("clear_tool_uses_20250919"),
            Self::Compact(_) => Some("compact_20260112"),
            Self::Other(edit) => edit.get("type")?.as_str(),
        }
    }

    /// Whether this is the [`ClearThinking`] strategy, however it is written.
    fn clears_thinking(&self) -> bool {
        self.strategy() == Self::from(ClearThinking::default()).strategy()
    }
}

/// [Tool result clearing] (`clear_tool_uses_20250919`): past a [`Trigger`],
/// the oldest tool results are replaced with a placeholder. Every option
/// left unset takes the API's default. A result about as short as the
/// placeholder is left alone, and not counted (seen on the wire,
/// 2026-12-23).
///
/// Needs [`Beta::ContextManagement`] (or [`Beta::CompactThreshold`]).
///
/// [Tool result clearing]: <https://platform.claude.com/docs/en/build-with-claude/context-editing#tool-result-clearing>
/// [`Beta::ContextManagement`]: crate::beta::Beta::ContextManagement
/// [`Beta::CompactThreshold`]: crate::beta::Beta::CompactThreshold
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ClearToolUses {
    /// When to clear. Defaults to 100,000 input tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<Trigger>,
    /// How many of the most recent tool uses stay. Defaults to 3; at most
    /// the [`Trigger::ToolUses`] value, if that is the trigger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<ToolUses>,
    /// Clear nothing unless at least this much goes, so that a clearing is
    /// worth the prompt cache it invalidates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_at_least: Option<InputTokens>,
    /// Names of the tools whose uses are never cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_tools: Option<Vec<Cow<'static, str>>>,
    /// Whether the calls' inputs are cleared too. By default they are not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_tool_inputs: Option<ClearInputs>,
}

impl ClearToolUses {
    /// Set [`trigger`](Self#structfield.trigger).
    pub fn trigger(mut self, trigger: Trigger) -> Self {
        self.trigger = Some(trigger);
        self
    }

    /// Set [`keep`](Self#structfield.keep).
    pub fn keep(mut self, tool_uses: u32) -> Self {
        self.keep = Some(tool_uses.into());
        self
    }

    /// Set [`clear_at_least`](Self#structfield.clear_at_least).
    pub fn clear_at_least(mut self, input_tokens: u32) -> Self {
        self.clear_at_least = Some(input_tokens.into());
        self
    }

    /// Set [`exclude_tools`](Self#structfield.exclude_tools).
    pub fn exclude_tools<S, Ss>(mut self, tools: Ss) -> Self
    where
        S: Into<Cow<'static, str>>,
        Ss: IntoIterator<Item = S>,
    {
        self.exclude_tools = Some(tools.into_iter().map(Into::into).collect());
        self
    }

    /// Set [`clear_tool_inputs`](Self#structfield.clear_tool_inputs): `true`
    /// for every tool, or the names of some.
    pub fn clear_tool_inputs(mut self, inputs: impl Into<ClearInputs>) -> Self {
        self.clear_tool_inputs = Some(inputs.into());
        self
    }
}

/// Which calls lose their inputs along with their results, in
/// [`ClearToolUses::clear_tool_inputs`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
#[non_exhaustive]
pub enum ClearInputs {
    /// Every tool's, or none.
    All(bool),
    /// These tools', by name.
    Tools(Vec<Cow<'static, str>>),
}

impl From<bool> for ClearInputs {
    fn from(all: bool) -> Self {
        Self::All(all)
    }
}

impl<S, const N: usize> From<[S; N]> for ClearInputs
where
    S: Into<Cow<'static, str>>,
{
    fn from(tools: [S; N]) -> Self {
        Self::Tools(tools.into_iter().map(Into::into).collect())
    }
}

impl<S> From<Vec<S>> for ClearInputs
where
    S: Into<Cow<'static, str>>,
{
    fn from(tools: Vec<S>) -> Self {
        Self::Tools(tools.into_iter().map(Into::into).collect())
    }
}

/// [Thinking block clearing] (`clear_thinking_20251015`): the thinking of all
/// but the most recent turns is removed. [`Prompt::thinking`] must be on.
///
/// Needs [`Beta::ContextManagement`], also beside a [`Compact`] edit, whose
/// own [`Beta::CompactThreshold`] does not cover it.
///
/// [Thinking block clearing]: <https://platform.claude.com/docs/en/build-with-claude/context-editing#thinking-block-clearing>
/// [`Prompt::thinking`]: crate::Prompt::thinking
/// [`Beta::ContextManagement`]: crate::beta::Beta::ContextManagement
/// [`Beta::CompactThreshold`]: crate::beta::Beta::CompactThreshold
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ClearThinking {
    /// Which turns keep their thinking. Defaults to the last one, on every
    /// model, also where leaving this edit out would keep all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<KeepThinking>,
}

impl ClearThinking {
    /// Keep the thinking of the last `turns` assistant turns, at least 1. The
    /// turn in progress counts, and so do turns without thinking.
    pub fn keep(mut self, turns: u32) -> Self {
        self.keep = Some(KeepThinking::ThinkingTurns { value: turns });
        self
    }

    /// Keep all thinking, whatever the model's default. This also keeps the
    /// prompt cache.
    pub fn keep_all(mut self) -> Self {
        self.keep = Some(KeepThinking::All);
        self
    }
}

/// The turns whose thinking [`ClearThinking`] keeps.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum KeepThinking {
    /// The last few assistant turns. See [`ClearThinking::keep`].
    #[non_exhaustive]
    ThinkingTurns {
        /// How many, at least 1.
        value: u32,
    },
    /// Every turn.
    All,
}

/// [Compaction at a token threshold] (`compact_20260112`): once the input
/// reaches the trigger, the API summarizes the conversation into a
/// [`Block::Compaction`] and carries on from it, within the same request.
/// Append the response as usual: the API ignores what comes before the block.
///
/// Needs [`Beta::CompactThreshold`]. Keep sending the edit: without it the
/// API rejects a conversation that holds the block it made.
///
/// ```
/// use misanthropic::{Prompt, prompt::Compact};
///
/// let prompt = Prompt::user("Help me build a website.")
///     .context_management(Compact::default().trigger(100_000));
/// ```
///
/// [Compaction at a token threshold]: <https://platform.claude.com/docs/en/build-with-claude/compaction-threshold>
/// [`Block::Compaction`]: crate::prompt::message::Block::Compaction
/// [`Beta::CompactThreshold`]: crate::beta::Beta::CompactThreshold
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Compact {
    /// When to compact. Defaults to 150,000 tokens; at least 50,000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<InputTokens>,
    /// Whether to stop after the summary, with [`StopReason::Compaction`],
    /// rather than go on to reply. Defaults to `false`.
    ///
    /// [`StopReason::Compaction`]: crate::response::StopReason::Compaction
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_after_compaction: Option<bool>,
    /// A summarization prompt to use *instead of* the API's own. With tools
    /// defined, tell the model not to call them here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<Cow<'static, str>>,
}

impl Compact {
    /// Set [`trigger`](Self#structfield.trigger).
    pub fn trigger(mut self, input_tokens: u32) -> Self {
        self.trigger = Some(input_tokens.into());
        self
    }

    /// Stop after the summary, for the caller to add to the conversation
    /// before the reply. Send the turn back to continue: it is
    /// [`Disposition::Paused`].
    ///
    /// [`Disposition::Paused`]: crate::response::Disposition::Paused
    pub fn pause(mut self) -> Self {
        self.pause_after_compaction = Some(true);
        self
    }

    /// Set [`instructions`](Self#structfield.instructions).
    pub fn instructions(
        mut self,
        instructions: impl Into<Cow<'static, str>>,
    ) -> Self {
        self.instructions = Some(instructions.into());
        self
    }
}

/// When a [`ClearToolUses`] applies.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Trigger {
    /// The prompt is longer than this many input tokens.
    #[non_exhaustive]
    InputTokens {
        /// How many, at least 1.
        value: u32,
    },
    /// The conversation holds more than this many tool uses.
    #[non_exhaustive]
    ToolUses {
        /// How many, at least 1.
        value: u32,
    },
}

impl Trigger {
    /// Past `value` [`InputTokens`](Self::InputTokens).
    pub const fn input_tokens(value: u32) -> Self {
        Self::InputTokens { value }
    }

    /// Past `value` [`ToolUses`](Self::ToolUses).
    pub const fn tool_uses(value: u32) -> Self {
        Self::ToolUses { value }
    }
}

/// A number of input tokens, as [`ClearToolUses`] and [`Compact`] write it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename = "input_tokens")]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "InputTokens",
        transform = crate::json_schema::Tag("input_tokens")
    )
)]
#[non_exhaustive]
pub struct InputTokens {
    /// How many.
    pub value: u32,
}

impl From<u32> for InputTokens {
    fn from(value: u32) -> Self {
        Self { value }
    }
}

/// A number of tool uses, as [`ClearToolUses::keep`] writes it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename = "tool_uses")]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "ToolUses",
        transform = crate::json_schema::Tag("tool_uses")
    )
)]
#[non_exhaustive]
pub struct ToolUses {
    /// How many.
    pub value: u32,
}

impl From<u32> for ToolUses {
    fn from(value: u32) -> Self {
        Self { value }
    }
}

/// [Compaction on demand], set with [`Prompt::compaction`]: the request gets
/// a summary of its messages back, a lone signed [`Block::Compaction`],
/// instead of a reply. Later requests send that block *in place of* those
/// messages.
///
/// Needs [`Beta::CompactOnDemand`], and so does every later request that
/// carries the block.
///
/// ```no_run
/// # #[cfg(feature = "client")]
/// # async fn run(
/// #     client: misanthropic::Client,
/// #     mut chat: misanthropic::Prompt,
/// # ) -> Result<(), Box<dyn std::error::Error>> {
/// use misanthropic::{prompt::Compaction, response::StopReason};
///
/// let ask = chat.clone().compaction(Compaction::summarize());
/// let summary = client.message(&ask).await?;
/// // Any other stop reason came without a summary: keep the messages.
/// if let Some(StopReason::Compaction) = summary.stop_reason {
///     chat.messages = vec![summary.into()];
/// }
/// # Ok(())
/// # }
/// ```
///
/// To keep the last turns word for word, leave them out of the request and put
/// the block in front of them. The API rejects a `compaction` request that sets
/// [`context_management`], [`stop_sequences`], an output [`format`], what
/// [remains] of a task budget, or a [`tool_choice`] that forces a tool, and one
/// that holds a [`running`] result or ends on an unanswered tool call.
///
/// [Compaction on demand]: <https://platform.claude.com/docs/en/build-with-claude/compaction-on-demand>
/// [`Prompt::compaction`]: crate::Prompt::compaction
/// [`Block::Compaction`]: crate::prompt::message::Block::Compaction
/// [`Beta::CompactOnDemand`]: crate::beta::Beta::CompactOnDemand
/// [`context_management`]: crate::Prompt::context_management
/// [`stop_sequences`]: crate::Prompt::stop_sequences
/// [`format`]: crate::prompt::OutputConfig::format
/// [`tool_choice`]: crate::Prompt::tool_choice
/// [remains]: crate::prompt::TaskBudget::remaining
/// [`running`]: crate::tool::Result::running
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Compaction {
    /// Summarize every message of the request.
    #[non_exhaustive]
    Summarize {
        /// A summarization prompt to use *instead of* the API's own, up to
        /// 16,384 characters. Tell the model what the summary must retain,
        /// and not to call tools.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<Cow<'static, str>>,
    },
}

impl Default for Compaction {
    fn default() -> Self {
        Self::summarize()
    }
}

impl Compaction {
    /// [`Summarize`](Self::Summarize) with the API's own prompt.
    pub const fn summarize() -> Self {
        Self::Summarize { instructions: None }
    }

    /// Summarize with `instructions` *instead of* the API's own prompt.
    pub fn instructions(
        self,
        instructions: impl Into<Cow<'static, str>>,
    ) -> Self {
        match self {
            Self::Summarize { .. } => Self::Summarize {
                instructions: Some(instructions.into()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Prompt, utils::roundtrip};

    /// A captured request, after checking that its context management and
    /// compaction survive the round trip. (Not all of it does literally: a
    /// string of content comes back as a text block.)
    fn captured(request: &str) -> Prompt {
        #[derive(Serialize, Deserialize)]
        struct Fields {
            context_management: Option<serde_json::Value>,
            compaction: Option<serde_json::Value>,
        }

        let prompt: Prompt = serde_json::from_str(request).unwrap();
        prompt.check_turn_order().unwrap();
        let sent: Fields = serde_json::from_str(request).unwrap();
        let ours: Fields =
            serde_json::from_value(serde_json::to_value(&prompt).unwrap())
                .unwrap();
        assert_eq!(ours.context_management, sent.context_management);
        assert_eq!(ours.compaction, sent.compaction);
        prompt
    }

    /// The captured requests are the shapes the API accepted.
    #[test]
    fn builders_write_the_captured_requests() {
        let prompt =
            captured(include_str!("../../test/data/requests/clear_tools.json"));
        let built = ClearToolUses::default()
            .trigger(Trigger::tool_uses(2))
            .keep(1)
            .clear_at_least(1)
            .exclude_tools(["other"])
            .clear_tool_inputs(["get_weather"]);
        assert_eq!(prompt.context_management, Some(built.into()));

        let prompt = captured(include_str!(
            "../../test/data/requests/clear_thinking.json"
        ));
        let built = ContextManagement::from(
            ClearToolUses::default()
                .trigger(Trigger::tool_uses(1))
                .keep(0),
        )
        .edit(ClearThinking::default().keep(1));
        assert_eq!(prompt.context_management, Some(built));

        let prompt = captured(include_str!(
            "../../test/data/requests/compact_threshold.json"
        ));
        let built = Compact::default().trigger(50_000);
        assert_eq!(prompt.context_management, Some(built.clone().into()));

        let prompt = captured(include_str!(
            "../../test/data/requests/compact_threshold_pause.json"
        ));
        let built = built.pause().instructions(
            "Say in one sentence what the log shows. Do not call tools.",
        );
        assert_eq!(prompt.context_management, Some(built.into()));

        let prompt = captured(include_str!(
            "../../test/data/requests/compact_on_demand.json"
        ));
        assert_eq!(prompt.compaction, Some(Compaction::default()));
    }

    /// The conversation that opened with a summary sends the block back as it
    /// came: the captured request, explicit `null` and all.
    #[test]
    fn a_signed_block_is_replayed_verbatim() {
        let request =
            include_str!("../../test/data/requests/compact_replay.json");
        let sent: serde_json::Value = serde_json::from_str(request).unwrap();
        let ours = serde_json::to_value(captured(request)).unwrap();
        let block = "/messages/0/content/0";
        assert_eq!(ours.pointer(block), sent.pointer(block));
    }

    /// One edit per strategy, thinking first: both 400s otherwise (probed
    /// on `count_tokens`, 2026-12-23).
    #[test]
    fn edits_replace_their_own_kind_and_thinking_leads() {
        let other = |keep: u32| {
            ContextEdit::Other(
                serde_json::json!({"type": "new_20990101", "keep": keep}),
            )
        };
        let prompt = Prompt::default()
            .context_management(ClearToolUses::default().keep(3))
            .add_context_edit(other(1))
            .add_context_edit(ClearThinking::default().keep_all())
            .add_context_edit(ClearToolUses::default().keep(4))
            .add_context_edit(other(2));
        assert_eq!(
            prompt.context_management.unwrap().edits,
            [
                ClearThinking::default().keep_all().into(),
                ClearToolUses::default().keep(4).into(),
                other(2),
            ]
        );
    }

    #[test]
    fn an_unknown_strategy_round_trips() {
        let edit: ContextEdit =
            roundtrip(r#"{"type":"clear_images_20990101","keep":2}"#);
        assert!(matches!(edit, ContextEdit::Other(_)));
        // `"all"` is the string form of `{"type": "all"}`; both are accepted.
        let edit: ContextEdit =
            roundtrip(r#"{"type":"clear_thinking_20251015","keep":"all"}"#);
        // It is still that strategy: one of each, and first.
        let edits: ContextManagement =
            [ClearToolUses::default().into(), edit.clone()]
                .into_iter()
                .collect::<ContextManagement>();
        assert_eq!(edits.edits[0], edit);
        let edits = edits.edit(ClearThinking::default().keep(2));
        assert_eq!(edits.edits.len(), 2);
        assert_eq!(edits.edits[0], ClearThinking::default().keep(2).into());
        assert!(matches!(edit, ContextEdit::Other(_)));
        let edit: ContextEdit = roundtrip(
            r#"{"type":"clear_thinking_20251015","keep":{"type":"all"}}"#,
        );
        assert_eq!(edit, ClearThinking::default().keep_all().into());
    }

    #[test]
    fn compaction_instructions() {
        assert_eq!(
            serde_json::to_string(
                &Compaction::summarize().instructions("Be brief.")
            )
            .unwrap(),
            r#"{"type":"summarize","instructions":"Be brief."}"#
        );
    }
}
