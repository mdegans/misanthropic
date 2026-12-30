use std::borrow::Cow;

use super::{
    CacheMissReason, Diagnostics, FallbackCreditUsage, IncompleteBlock,
    InputTransformation, Iteration, IterationKind, Meta, UnknownError,
    meta::Attached,
};
use crate::{
    model,
    prompt::{self, ResumptionToken, Skill, Speed},
    stream::{Delta, MessageDelta},
};
use serde::{Deserialize, Serialize};

/// Errors returned by [`Message::json`].
///
/// Says why there is no `T`: the model refused, called a tool instead of
/// emitting text, never matched the schema, did not finish the turn or stopped
/// for a reason this crate doesn't know, or the message had no text block, or
/// one that failed to deserialize. It doesn't show what is in the text.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum JsonError {
    /// The response has [`StopReason::Refusal`]: the model declined to
    /// produce structured output.
    #[error("model refused to produce structured output")]
    Refusal,
    /// The response has [`StopReason::ToolUse`]: no text block is
    /// available to parse.
    #[error("response is a tool_use, not structured output")]
    ToolUse,
    /// The response has [`StopReason::SchemaEnforcementFailed`]: the output
    /// never matched the schema, so there is nothing valid to parse. The
    /// response is billed all the same.
    #[error("the model's output never matched the schema")]
    SchemaEnforcementFailed,
    /// The turn is not finished: it was cut off at a limit
    /// ([`StopReason::MaxTokens`], [`StopReason::ServerTimeout`] or
    /// [`StopReason::ModelContextWindowExceeded`]), or stopped to go on in
    /// another request ([`StopReason::PauseTurn`] or
    /// [`StopReason::Compaction`]). Its text can parse all the same, as less
    /// than the model meant to say.
    #[error("the reply is not finished ({0:?}), so its JSON may be cut short")]
    Unfinished(StopReason),
    /// The message contains no [`Text`] [`Block`].
    ///
    /// [`Text`]: crate::prompt::message::Block::Text
    /// [`Block`]: crate::prompt::message::Block
    #[error("response contains no text block")]
    NoTextBlock,
    /// The text block failed to deserialize into the target type.
    #[error("failed to deserialize structured output: {0}")]
    Json(#[from] serde_json::Error),
    /// The response has a [`StopReason::Other`]: nothing says the output is
    /// complete or valid.
    #[error(
        "the model stopped for an unknown reason: {}",
        crate::utils::name(.0)
    )]
    UnknownStopReason(Cow<'static, str>),
}

crate::utils::debug_by_display!(JsonError);

/// A [`prompt::Message`] with additional response metadata.
#[derive(Clone, Debug, Serialize, Deserialize, derive_more::Display)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[display("{}", inner)]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct Message {
    /// Unique `id` for the message.
    pub id: Cow<'static, str>,
    /// Object-type discriminator the wire sends inside `message_start` (and
    /// non-streaming responses): always `"message"`. Absent on older API
    /// versions, so optional and skipped when `None`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// Inner [`prompt::message`].
    #[serde(flatten)]
    pub inner: prompt::AssistantMessage,
    /// [`crate::model::Model`] that generated the message.
    pub model: model::Model,
    /// The reason the model stopped generating tokens.
    pub stop_reason: Option<StopReason>,
    /// If the [`StopReason`] was [`StopSequence`], this is the sequence that
    /// triggered it.
    ///
    /// [`StopSequence`]: StopReason::StopSequence
    pub stop_sequence: Option<Cow<'static, str>>,
    /// Structured detail about why the model stopped — populated on
    /// [`Refusal`](StopReason::Refusal), and on every stop of a
    /// [resumable](crate::Prompt::resumable) request, explicitly `null`
    /// otherwise. See [`StopDetails`].
    ///
    /// Boxed because it is absent on the vast majority of turns, keeping
    /// [`Message`] small.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_details: Option<Box<StopDetails>>,
    /// Usage statistics for the message.
    #[serde(default)]
    pub usage: Usage,
    /// The [code execution] container backing this turn, present when the
    /// request used the [`code_execution`] tool. Pass its
    /// `id` to [`Prompt::container`] to resume the *same*
    /// container — required when a [programmatic tool call] paused the turn and
    /// you are sending its [`tool::Result`](crate::tool::Result) back.
    ///
    /// [code execution]: crate::tool::ServerMethodDef::code_execution
    /// [`code_execution`]: crate::tool::ServerMethodDef::code_execution
    /// [`Prompt::container`]: crate::Prompt::container
    /// [programmatic tool call]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    ///
    /// Boxed because it is absent on the vast majority of turns (only code
    /// execution populates it), keeping [`Message`] small.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<Box<Container>>,
    /// Why the prompt cache missed, when the request asked with
    /// [`Prompt::diagnostics`]. `None` if it didn't, or if nothing diverged;
    /// see [`Self::cache_miss_reason`].
    ///
    /// [`Prompt::diagnostics`]: crate::Prompt::diagnostics
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Box<Diagnostics>>,
    /// The block the response stopped inside, which is not in the content.
    /// Only a [resumable] request's response has this, and it's empty when
    /// the response stopped between blocks. A stream's is assembled by
    /// [`FilterExt::with_message`].
    ///
    /// [resumable]: crate::Prompt::resumable
    /// [`FilterExt::with_message`]: crate::stream::FilterExt::with_message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete_content: Option<Vec<IncompleteBlock>>,
    /// What the request's [`context_management`] edits did: empty when none
    /// applied, `None` when the request had none (and in
    /// [`MessageStart`](crate::stream::Event::MessageStart)).
    ///
    /// [`context_management`]: crate::Prompt::context_management
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_management: Option<Box<ContextManagement>>,
    /// The request's thinking blocks that failed a check, one entry each.
    /// `Some` (empty when none did) only with
    /// [`Beta::ThinkingBindingControls`] — see [`InputTransformation`].
    ///
    /// [`Beta::ThinkingBindingControls`]: crate::Beta::ThinkingBindingControls
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_transformations: Option<Vec<InputTransformation>>,
    /// Deltas of a stream that this crate doesn't know, for blocks it does,
    /// in order. Those blocks lack what these add; a tool call that got one
    /// is not in the content at all. Filled by
    /// [`FilterExt::with_message`], and not a field of the API's: empty in a
    /// response that was not streamed.
    ///
    /// [`FilterExt::with_message`]: crate::stream::FilterExt::with_message
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_deltas: Vec<Delta>,
    /// See [`Self::meta`].
    #[serde(skip)]
    pub(crate) meta: Attached,
}

/// The [context edits] applied to a request, on
/// [`Message::context_management`]. A compaction is not among them: it is a
/// [`Block::Compaction`](crate::prompt::message::Block::Compaction).
///
/// [context edits]: <https://platform.claude.com/docs/en/build-with-claude/context-editing#context-editing-response>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(rename = "ContextManagementResult")
)]
pub struct ContextManagement {
    /// The edits that cleared something.
    #[serde(default)]
    pub applied_edits: Vec<AppliedEdit>,
}

/// What one [`ContextEdit`](crate::prompt::ContextEdit) cleared.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "type")]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub enum AppliedEdit {
    /// By [`ClearToolUses`](crate::prompt::ClearToolUses).
    #[serde(rename = "clear_tool_uses_20250919")]
    #[non_exhaustive]
    ClearToolUses {
        /// Tool uses whose results were cleared.
        cleared_tool_uses: u64,
        /// Input tokens cleared.
        cleared_input_tokens: u64,
    },
    /// By [`ClearThinking`](crate::prompt::ClearThinking).
    #[serde(rename = "clear_thinking_20251015")]
    #[non_exhaustive]
    ClearThinking {
        /// Assistant turns whose thinking was cleared.
        cleared_thinking_turns: u64,
        /// Input tokens cleared.
        cleared_input_tokens: u64,
    },
    /// By a strategy not yet modeled, preserved verbatim.
    #[serde(untagged)]
    Other(serde_json::Value),
}

impl ContextManagement {
    /// These edits, for providers (see [`Message::builder`]) and tests.
    pub fn new(applied_edits: impl IntoIterator<Item = AppliedEdit>) -> Self {
        Self {
            applied_edits: applied_edits.into_iter().collect(),
        }
    }
}

impl AppliedEdit {
    /// A [`ClearToolUses`](Self::ClearToolUses) that cleared this much.
    pub fn clear_tool_uses(tool_uses: u64, input_tokens: u64) -> Self {
        Self::ClearToolUses {
            cleared_tool_uses: tool_uses,
            cleared_input_tokens: input_tokens,
        }
    }

    /// A [`ClearThinking`](Self::ClearThinking) that cleared this much.
    pub fn clear_thinking(turns: u64, input_tokens: u64) -> Self {
        Self::ClearThinking {
            cleared_thinking_turns: turns,
            cleared_input_tokens: input_tokens,
        }
    }

    /// Input tokens this edit cleared; `None` if an unmodeled edit reports
    /// none.
    pub fn cleared_input_tokens(&self) -> Option<u64> {
        match self {
            Self::ClearToolUses {
                cleared_input_tokens,
                ..
            }
            | Self::ClearThinking {
                cleared_input_tokens,
                ..
            } => Some(*cleared_input_tokens),
            Self::Other(raw) => raw.get("cleared_input_tokens")?.as_u64(),
        }
    }
}

/// The [code execution] container backing a response turn (the `container`
/// field). Pass it to [`Prompt::container`](crate::Prompt::container) to resume
/// the same sandbox with the same skills, or just its [`id`](Self::id).
///
/// [code execution]: crate::tool::ServerMethodDef::code_execution
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct Container {
    /// The container id (`container_…`), reused via [`Prompt::container`].
    ///
    /// [`Prompt::container`]: crate::Prompt::container
    pub id: Cow<'static, str>,
    /// A time (RFC 3339) that moves on as the container is used. No deadline
    /// of yours: a container [can be reused] for 30 days after its creation,
    /// as a request with its [`id`](Self::id) restores an idle one, and a
    /// [programmatic call] waits only about 4 minutes for its result, however
    /// late this is.
    ///
    /// [can be reused]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool#container-reuse>
    /// [programmatic call]: crate::tool::Use::caller
    pub expires_at: Cow<'static, str>,
    /// The [`Skill`]s this request loaded, at the versions they resolved to.
    /// Absent when it loaded none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<Skill>>,
}

impl Container {
    /// A container with no skills, for providers (see [`Message::builder`])
    /// and tests; `expires_at` is an RFC 3339 time.
    pub fn new(
        id: impl Into<Cow<'static, str>>,
        expires_at: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            id: id.into(),
            expires_at: expires_at.into(),
            skills: None,
        }
    }
}

impl Message {
    /// The [`Meta`]data of the HTTP response the message came in: its request
    /// id, and what is left of the rate limits. Empty if it did not come
    /// straight from one.
    ///
    /// ```rust,no_run
    /// # use misanthropic::response;
    /// # fn example(message: response::Message) {
    /// if let Some(id) = &message.meta().request_id {
    ///     println!("request {id}");
    /// }
    /// # }
    /// ```
    pub fn meta(&self) -> &Meta {
        self.meta.get()
    }

    /// Attach this [`Meta`]data, for providers and tests. It is not part of
    /// the message: see [`Meta`].
    pub fn with_meta(mut self, meta: Meta) -> Self {
        self.meta = meta.into();
        self
    }

    /// Apply a [`MessageDelta`] with metadata to the message. What else its
    /// [event](crate::stream::Event::MessageDelta) carries, such as the usage,
    /// is not in it: [`FilterExt::with_message`] applies the whole event.
    ///
    /// [`FilterExt::with_message`]: crate::stream::FilterExt::with_message
    pub fn apply_delta(&mut self, delta: MessageDelta) {
        if let Some(stop_reason) = delta.stop_reason {
            self.stop_reason = Some(stop_reason);
        }
        if let Some(stop_sequence) = delta.stop_sequence {
            self.stop_sequence = Some(stop_sequence);
        }
        if let Some(stop_details) = delta.stop_details {
            self.stop_details = Some(stop_details);
        }
        if let Some(container) = delta.container {
            self.container = Some(container);
        }
    }

    /// Get the [`tool::Use`] from the message if the [`StopReason`] was
    /// [`StopReason::ToolUse`] and the final message [`Content`] [`Block`] is
    /// [`ToolUse`].
    ///
    /// Only the *last* call: complete only when parallel tool use is
    /// disabled. Prefer [`Self::tool_uses`], answering every call in one
    /// user turn.
    ///
    /// [`Content`]: crate::prompt::message::Content
    /// [`Block`]: crate::prompt::message::Block
    /// [`tool::Use`]: crate::tool::Use
    /// [`ToolUse`]: crate::prompt::message::Block::ToolUse
    pub fn tool_use(&self) -> Option<&crate::tool::Use> {
        if !matches!(self.stop_reason, Some(StopReason::ToolUse)) {
            return None;
        }

        self.inner.content.last()?.tool_use()
    }

    /// Every client [`tool::Use`] in the turn, in order — the parallel-call
    /// twin of [`Self::tool_use`], and the same gate: empty unless the
    /// [`StopReason`] is [`StopReason::ToolUse`]. A call cut short is still
    /// valid JSON (captured live, streamed or not): a [`StopSequence`]
    /// matched inside a string argument keeps it, cut at the match;
    /// [`MaxTokens`] keeps only the completed arguments, dropping the one in
    /// progress whole. So a turn's calls are only safe to run once its stop
    /// reason says so.
    ///
    /// The calls of a model that declined, those before a
    /// [`Block::Fallback`], are left out as in [`Content::tool_uses`]: they
    /// are never to be run.
    ///
    /// [`Block::Fallback`]: crate::prompt::message::Block::Fallback
    /// [`Content::tool_uses`]: crate::prompt::message::Content::tool_uses
    /// [`tool::Use`]: crate::tool::Use
    /// [`StopSequence`]: StopReason::StopSequence
    /// [`MaxTokens`]: StopReason::MaxTokens
    pub fn tool_uses(&self) -> impl Iterator<Item = &crate::tool::Use> {
        let dispatchable =
            matches!(self.stop_reason, Some(StopReason::ToolUse));
        self.inner.content.tool_uses().filter(move |_| dispatchable)
    }

    /// Why the prompt cache could not reuse the previous request's prefix, if
    /// [`diagnostics`](Self#structfield.diagnostics) says.
    pub fn cache_miss_reason(&self) -> Option<&CacheMissReason> {
        self.diagnostics.as_ref()?.cache_miss_reason.as_ref()
    }

    /// Whether a [fallback model](crate::Prompt::fallbacks) answered, in
    /// place of the one requested. [`Self::model`] names it. False for a
    /// [`Refusal`](StopReason::Refusal), as then none did.
    pub fn used_fallback(&self) -> bool {
        !matches!(self.stop_reason, Some(StopReason::Refusal))
            && self
                .usage
                .iterations
                .iter()
                .flatten()
                .any(|step| step.kind == IterationKind::FallbackMessage)
    }

    /// Whether the response holds anything this crate kept without
    /// understanding. The rest of it can be used as ever, but don't run its
    /// tools: see [`Disposition::ToolUse`]. To refuse one, see
    /// [`Self::deny_unknown`]. What counts:
    ///
    /// - whatever [`Block::has_unknown`] means, in any block of the content: a
    ///   [`Block::Other`], the unmodeled content of a server tool's or an MCP
    ///   server's result, a citation, a caller, a change of tools;
    /// - [`unknown_deltas`](Self::unknown_deltas);
    /// - an [`IncompleteBlock::Other`], or a citation or caller in another
    ///   incomplete block;
    /// - a [`StopReason::Other`].
    ///
    /// Not covered, as it is about the response and not in it, is any other
    /// field with an `Other` of its own: a [`RefusalCategory`], a
    /// [`ResumptionStatus`], an [`AppliedEdit`], an [`IterationKind`], an
    /// [`InputTransformation`] or its [`BindingMismatch`], a
    /// [`CacheMissReason`], a [`SkillSource`] of the container's, the
    /// [`FallbackTrigger`] of a fallback block, a [`FallbackCreditStatus`] and
    /// its [`CreditRefusal`], and a model this crate has no name for. A *field*
    /// this crate doesn't have is not kept at all.
    ///
    /// [`BindingMismatch`]: super::BindingMismatch
    /// [`SkillSource`]: crate::prompt::SkillSource
    /// [`FallbackTrigger`]: crate::prompt::FallbackTrigger
    /// [`FallbackCreditStatus`]: super::FallbackCreditStatus
    /// [`CreditRefusal`]: super::CreditRefusal
    ///
    /// Nor are the unknown events of a stream, which are no part of the
    /// message: [`FilterExt::deny_unknown`] sees those.
    ///
    /// [`Block::has_unknown`]: crate::prompt::message::Block::has_unknown
    /// [`Block::Other`]: crate::prompt::message::Block::Other
    /// [`FilterExt::deny_unknown`]: crate::stream::FilterExt::deny_unknown
    pub fn has_unknown(&self) -> bool {
        self.unknown().is_some()
    }

    /// This message, or an error that names the first thing in it this crate
    /// doesn't know: exactly what [`Self::has_unknown`] lists. For a stream,
    /// see [`FilterExt::deny_unknown`].
    ///
    /// ```no_run
    /// # #[cfg(feature = "client")]
    /// # async fn strict(
    /// #     client: misanthropic::Client,
    /// #     prompt: misanthropic::Prompt,
    /// # ) -> misanthropic::client::Result<()> {
    /// let message = client.message(&prompt).await?.deny_unknown()?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`FilterExt::deny_unknown`]: crate::stream::FilterExt::deny_unknown
    pub fn deny_unknown(self) -> Result<Self, UnknownError> {
        match self.unknown() {
            Some(error) => Err(error.shown()),
            None => Ok(self),
        }
    }

    /// The first thing [`has_unknown`](Self::has_unknown) means.
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        let incomplete = || self.incomplete_content.iter().flatten();
        self.inner
            .content
            .unknown()
            .or_else(|| self.unknown_deltas.iter().find_map(Delta::unknown))
            .or_else(|| incomplete().find_map(IncompleteBlock::unknown))
            .or_else(|| self.stop_reason.as_ref()?.unknown())
    }

    /// The token to continue this turn with on the same model, if it paused
    /// with one. [`Prompt::resume`] uses it.
    ///
    /// [`Prompt::resume`]: crate::Prompt::resume
    pub fn resumption_token(&self) -> Option<&ResumptionToken> {
        match self.stop_details.as_ref()?.resumption.as_ref()? {
            ResumptionStatus::Available { token } => Some(token),
            _ => None,
        }
    }

    /// Whether this answers a cache pre-warm ([`Prompt::prewarm`]): no
    /// content, as the request asked for no output, which is not a turn cut
    /// short. What was written to the cache is in the [`usage`](Self::usage).
    ///
    /// [`Prompt::prewarm`]: crate::Prompt::prewarm
    pub fn is_prewarm(&self) -> bool {
        // A clipped turn, or summary, can come back with no content too, but
        // not for free.
        matches!(self.stop_reason, Some(StopReason::MaxTokens))
            && self.usage.billed().output_tokens == 0
            && self.inner.content.is_empty()
            && self.incomplete_content.as_ref().is_none_or(Vec::is_empty)
    }

    /// What a driver must do next with this turn — see [`Disposition`].
    pub fn disposition(&self) -> Disposition {
        use prompt::message::Block;

        // A compaction to resend nothing after: signed, so asked for on its
        // own, or without a summary.
        let dead_end = matches!(
            self.inner.content.last(),
            Some(
                Block::Compaction {
                    signature: Some(_),
                    ..
                } | Block::Compaction { content: None, .. }
            )
        );
        match &self.stop_reason {
            Some(StopReason::PauseTurn) => Disposition::Paused,
            // Nothing was asked for, so nothing was cut short.
            Some(StopReason::MaxTokens) if self.is_prewarm() => {
                Disposition::Done
            }
            // A refused or failed summary stops the turn too, and leaves the
            // block without one: resending would only try it again.
            Some(StopReason::Compaction | StopReason::Refusal) if dead_end => {
                Disposition::Compaction
            }
            Some(StopReason::Compaction) => Disposition::Paused,
            Some(
                StopReason::MaxTokens
                | StopReason::ServerTimeout
                | StopReason::ModelContextWindowExceeded,
            ) => Disposition::Clipped,
            Some(StopReason::SchemaEnforcementFailed) => Disposition::Discard,
            Some(StopReason::ToolUse) => Disposition::ToolUse,
            Some(StopReason::Other(_)) => Disposition::Other,
            Some(
                StopReason::EndTurn
                | StopReason::StopSequence
                | StopReason::Refusal,
            ) => Disposition::Done,
            // No stop reason (a provider that doesn't report one): the
            // content is all there is to go on — raw, as `tool_uses` is gated.
            None if self.inner.content.tool_uses().next().is_some() => {
                Disposition::ToolUse
            }
            None => Disposition::Done,
        }
    }

    /// This response as the latest of its [message thread], for the next
    /// [`Prompt::on_thread`]. Push the response onto the prompt first (or
    /// [`resume`] from it).
    ///
    /// `None` where the next turn should start a new thread from the full
    /// conversation: after a [`Refusal`] (drop or rephrase the refused turn),
    /// a response to [`Discard`] or [clipped] (the thread may hold a turn the
    /// prompt doesn't; one with a [`resumption_token`] continues), an empty
    /// one (which is not to be seated, see [`Done`]), one the API does not
    /// store (a [fallback model] wrote it, or it holds a
    /// [compaction]), or a stream that ended before its stop reason.
    ///
    /// [message thread]: <https://platform.claude.com/docs/en/build-with-claude/message-threads>
    /// [`Prompt::on_thread`]: crate::Prompt::on_thread
    /// [`resume`]: crate::Prompt::resume
    /// [`Refusal`]: StopReason::Refusal
    /// [`Discard`]: Disposition::Discard
    /// [`Done`]: Disposition::Done
    /// [clipped]: Disposition::Clipped
    /// [`resumption_token`]: Self::resumption_token
    /// [fallback model]: Self::used_fallback
    /// [compaction]: crate::prompt::message::Block::Compaction
    pub fn thread(&self) -> Option<prompt::ThreadId> {
        let content = &self.inner.content;
        let continues = match self.stop_reason.as_ref()? {
            StopReason::PauseTurn => true,
            // With no block the prompt has no turn to name, so all of it is
            // sent.
            StopReason::EndTurn
            | StopReason::StopSequence
            | StopReason::ToolUse => !content.is_empty(),
            // The token goes on from where it stopped.
            StopReason::MaxTokens | StopReason::ServerTimeout => {
                self.resumption_token().is_some() && !content.is_empty()
            }
            StopReason::Refusal
            | StopReason::ModelContextWindowExceeded
            | StopReason::SchemaEnforcementFailed
            | StopReason::Compaction
            | StopReason::Other(_) => false,
        };
        let stored =
            !self.used_fallback() && !content.iter().any(|b| b.is_compaction());
        (continues && stored).then(|| self.id.clone().into())
    }

    /// Parse the last [`Text`] [`Block`] as JSON into `T`. Intended for use
    /// with [`Prompt::output_config`]: when structured output is enabled, that
    /// block matches the supplied schema. What comes before it doesn't have
    /// to: thinking, text written around a [server tool]'s calls, or, before a
    /// [`Fallback`], the unfinished JSON of a model that declined.
    ///
    /// # Errors
    /// The [`stop_reason`] is checked before the text, so callers can handle a
    /// [`Refusal`] and the like without inspecting it: see [`JsonError`]. A
    /// reply that was cut off or paused is a [`JsonError::Unfinished`], even
    /// if its text parses. One with no [`stop_reason`] is taken for finished.
    ///
    /// [`Text`]: crate::prompt::message::Block::Text
    /// [`Fallback`]: crate::prompt::message::Block::Fallback
    /// [`Block`]: crate::prompt::message::Block
    /// [`Prompt::output_config`]: crate::Prompt::output_config
    /// [`Refusal`]: StopReason::Refusal
    /// [`stop_reason`]: Message::stop_reason
    /// [server tool]: crate::tool::ServerMethodDef
    pub fn json<T>(&self) -> Result<T, JsonError>
    where
        T: serde::de::DeserializeOwned,
    {
        use crate::prompt::message::Block;

        match &self.stop_reason {
            Some(StopReason::Refusal) => return Err(JsonError::Refusal),
            Some(StopReason::ToolUse) => return Err(JsonError::ToolUse),
            Some(StopReason::SchemaEnforcementFailed) => {
                return Err(JsonError::SchemaEnforcementFailed);
            }
            Some(StopReason::Other(reason)) => {
                return Err(JsonError::UnknownStopReason(reason.clone()));
            }
            // Nothing was asked for, so nothing was cut short.
            Some(StopReason::MaxTokens) if self.is_prewarm() => {}
            Some(
                reason @ (StopReason::MaxTokens
                | StopReason::ServerTimeout
                | StopReason::ModelContextWindowExceeded
                | StopReason::PauseTurn
                | StopReason::Compaction),
            ) => return Err(JsonError::Unfinished(reason.clone())),
            Some(StopReason::EndTurn | StopReason::StopSequence) | None => {}
        }

        let text: &str = self
            .inner
            .content
            .after_fallback()
            .iter()
            .rev()
            .find_map(|b| match b {
                Block::Text { text, .. } => Some(text.as_ref()),
                _ => None,
            })
            .ok_or(JsonError::NoTextBlock)?;

        serde_json::from_str(text).map_err(|error| {
            let shown = crate::utils::json_error(&error);
            JsonError::Json(match shown == error.to_string() {
                true => error,
                // It keeps the line and column.
                false => serde::de::Error::custom(shown),
            })
        })
    }

    /// Remove an incomplete thought from the message. If after removal, the
    /// message is empty, `None` is returned.
    ///
    /// See also [`prompt::Message::remove_incomplete_thought`].
    pub fn remove_incomplete_thought(self) -> Option<Self> {
        let inner = self.inner.remove_incomplete_thought()?;
        Some(Self { inner, ..self })
    }

    /// Construction path for inference *providers* — local engines and
    /// proxies that synthesize a response rather than deserialize one off
    /// the wire. The [`Client`] never needs this. Everything not set
    /// defaults: a fresh UUID [`id`], [`Kind::Message`], `None` stop
    /// metadata, [`Usage::default`].
    ///
    /// [`Client`]: crate::Client
    /// [`id`]: Message::id
    pub fn builder(
        model: impl Into<model::Model>,
        inner: prompt::AssistantMessage,
    ) -> Builder {
        Builder {
            message: Message {
                id: Cow::Owned(uuid::Uuid::new_v4().to_string()),
                kind: Some(Kind::Message),
                inner,
                model: model.into(),
                stop_reason: None,
                stop_sequence: None,
                stop_details: None,
                usage: Usage::default(),
                container: None,
                diagnostics: None,
                incomplete_content: None,
                context_management: None,
                input_transformations: None,
                meta: Attached::default(),
                unknown_deltas: vec![],
            },
        }
    }
}

/// Builder for a provider-side [`Message`] — see [`Message::builder`].
#[derive(Clone, Debug)]
pub struct Builder {
    message: Message,
}

impl Builder {
    /// Override the generated UUID [`id`](Message::id) — e.g. to correlate
    /// the response with an out-of-band stream.
    pub fn id(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        self.message.id = id.into();
        self
    }

    /// The reason the model stopped. Accepts a bare [`StopReason`] or an
    /// `Option` passed straight through.
    pub fn stop_reason(
        mut self,
        stop_reason: impl Into<Option<StopReason>>,
    ) -> Self {
        self.message.stop_reason = stop_reason.into();
        self
    }

    /// The stop sequence that fired, if [`stop_reason`](Self::stop_reason)
    /// is [`StopSequence`](StopReason::StopSequence).
    pub fn stop_sequence(
        mut self,
        stop_sequence: impl Into<Option<Cow<'static, str>>>,
    ) -> Self {
        self.message.stop_sequence = stop_sequence.into();
        self
    }

    /// Structured stop detail — see [`StopDetails`].
    pub fn stop_details(
        mut self,
        stop_details: impl Into<Option<Box<StopDetails>>>,
    ) -> Self {
        self.message.stop_details = stop_details.into();
        self
    }

    /// Usage statistics. Accepts [`Usage`] or bare [`TokenCounts`].
    pub fn usage(mut self, usage: impl Into<Usage>) -> Self {
        self.message.usage = usage.into();
        self
    }

    /// The code-execution container backing the turn — see
    /// [`Container`].
    pub fn container(
        mut self,
        container: impl Into<Option<Box<Container>>>,
    ) -> Self {
        self.message.container = container.into();
        self
    }

    /// The cache [`Diagnostics`] for the turn.
    pub fn diagnostics(
        mut self,
        diagnostics: impl Into<Option<Box<Diagnostics>>>,
    ) -> Self {
        self.message.diagnostics = diagnostics.into();
        self
    }

    /// What the request's context edits did — see [`ContextManagement`].
    pub fn context_management(
        mut self,
        context_management: impl Into<Option<Box<ContextManagement>>>,
    ) -> Self {
        self.message.context_management = context_management.into();
        self
    }

    /// What became of the request's thinking blocks — see
    /// [`InputTransformation`].
    pub fn input_transformations(
        mut self,
        entries: impl Into<Option<Vec<InputTransformation>>>,
    ) -> Self {
        self.message.input_transformations = entries.into();
        self
    }

    /// Streamed deltas this crate doesn't know — see
    /// [`Message::unknown_deltas`].
    pub fn unknown_deltas(
        mut self,
        deltas: impl IntoIterator<Item = Delta>,
    ) -> Self {
        self.message.unknown_deltas = deltas.into_iter().collect();
        self
    }

    /// The block a [resumable](crate::Prompt::resumable) response stopped
    /// inside — see [`IncompleteBlock`].
    pub fn incomplete_content(
        mut self,
        blocks: impl Into<Option<Vec<IncompleteBlock>>>,
    ) -> Self {
        self.message.incomplete_content = blocks.into();
        self
    }

    /// The [`Meta`]data of the response — see [`Message::meta`].
    pub fn meta(mut self, meta: Meta) -> Self {
        self.message.meta = meta.into();
        self
    }

    /// Finish. Infallible — every field has a sane provider-side default.
    pub fn build(self) -> Message {
        self.message
    }
}

/// Reason the model stopped generating tokens. A reason this crate doesn't
/// know is an [`Other`](Self::Other) and round-trips.
#[derive(
    Clone, Debug, Hash, Serialize, Deserialize, derive_more::IsVariant,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
// Test-only (`strum` is a dev-dep): lets `test_disposition` visit every
// variant.
#[cfg_attr(test, derive(strum::EnumIter, strum::VariantNames))]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum StopReason {
    /// The model reached a natural stopping point.
    EndTurn,
    /// Maximum tokens reached.
    MaxTokens,
    /// A stop sequence was generated.
    StopSequence,
    /// A tool was used.
    ToolUse,
    /// A long-running [`ServerMethodDef`] (e.g. web search) paused the turn. Send
    /// the response's content back as an [`Assistant`] message in a follow-up
    /// request — keeping the same tools — to let the model continue. See
    /// [server tools].
    ///
    /// [`ServerMethodDef`]: crate::tool::ServerMethodDef
    /// [`Assistant`]: crate::prompt::message::Role::Assistant
    /// [server tools]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/server-tools>
    PauseTurn,
    /// The model refused to produce output, typically due to a conflict
    /// between the request and its safety constraints. When this occurs
    /// with [`Prompt::output_config`], the response body may not match
    /// the requested schema; see [Anthropic docs on invalid outputs].
    ///
    /// [`Prompt::output_config`]: crate::Prompt::output_config
    /// [Anthropic docs on invalid outputs]: <https://docs.anthropic.com/en/docs/build-with-claude/structured-outputs#invalid-outputs>
    Refusal,
    /// The model reached its context window limit, so the turn is cut off
    /// like a [`MaxTokens`](Self::MaxTokens) one, and raising `max_tokens`
    /// will not help: the input has to shrink. Returned by Claude 4.5 and
    /// later models. See [handling stop reasons].
    ///
    /// [handling stop reasons]: <https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons>
    ModelContextWindowExceeded,
    /// The output never matched the schema of the
    /// [output format](crate::Prompt::output_config) or of a strict tool.
    /// The content can be empty or cut short: discard the response and run
    /// none of its tool calls. It is billed and reports usage. Returned as
    /// an HTTP 200 by models later than Claude 5.5 (see [structured outputs
    /// on later models]); a local grammar engine can report it for a
    /// grammar it could not satisfy.
    ///
    /// [structured outputs on later models]: <https://platform.claude.com/docs/en/build-with-claude/structured-outputs/later-models>
    SchemaEnforcementFailed,
    /// The request ran into the [server timeout], so the turn is cut off
    /// like a [`MaxTokens`](Self::MaxTokens) one. Only a [resumable] request
    /// stops so; any other gets an error.
    ///
    /// [server timeout]: <https://platform.claude.com/docs/en/build-with-claude/resumption-requests#server-timeout>
    /// [resumable]: crate::Prompt::resumable
    ServerTimeout,
    /// The turn stopped after a [`Block::Compaction`]: a [`Compact`] edit that
    /// [pauses], or a [`Compaction`] request, whose whole answer this is.
    ///
    /// [`Block::Compaction`]: crate::prompt::message::Block::Compaction
    /// [`Compact`]: crate::prompt::Compact
    /// [pauses]: crate::prompt::Compact::pause
    /// [`Compaction`]: crate::prompt::Compaction
    Compaction,
    /// A reason this crate doesn't know, by its wire name — e.g. one
    /// Anthropic adds after this release. Never treated as a clean finish:
    /// see [`Disposition::Other`].
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

impl StopReason {
    /// The error that names this reason, if it is an [`Other`](Self::Other).
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        match self {
            Self::Other(kind) => Some(UnknownError::StopReason {
                kind: kind.to_string(),
            }),
            _ => None,
        }
    }
}

/// What a driver must do next with a response [`Message`] — the pause / clip /
/// dispatch lore in one place, classified by [`Message::disposition`] from its
/// [`StopReason`] ([`stop_reason`](Message::stop_reason) stays available for
/// finer policy). Pure classification: *how* to handle a clip or a pause is
/// driver policy.
///
/// `#[non_exhaustive]`, as the API keeps finding new ways to stop. In the `_`
/// arm, do as for [`Other`](Self::Other): don't seat the turn, parse it or
/// dispatch its calls. Name the rest, so that nothing you know ends up there.
///
/// # Example
///
/// A minimal agent loop — `Prompt::user` to start, [`Prompt::seat_with`] to append:
///
/// ```no_run
/// # #[cfg(feature = "client")]
/// use misanthropic::{
///     Client, Prompt,
///     prompt::message::{Block, Role, SystemMessage},
///     response::Disposition,
///     tool::{Tool, ToolBox},
/// };
///
/// # #[cfg(feature = "client")]
/// # async fn run(
/// #     client: Client,
/// #     mut toolbox: ToolBox,
/// # ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// // Infallible: a lone text turn is legal by construction — no `?`.
/// let mut prompt = Prompt::user("Run the tests and summarize the failures.")
///     .system("You are a careful CI assistant.");
/// toolbox.prepare(&mut prompt).await?;
/// // `seat`'s pending-system buffer is caller-owned; it outlives rounds.
/// let mut pending: Vec<SystemMessage> = vec![];
///
/// // A round budget, so a model that calls tools forever stops.
/// for _ in 0..8 {
///     let response = client.message(&prompt).await?;
///
///     match response.disposition() {
///         // max_tokens: a clipped turn's tool calls can be valid JSON that
///         // is missing arguments the model never emitted. Never seat or
///         // dispatch it: hand back, to raise `max_tokens` (or ask for
///         // brevity) and resend.
///         Disposition::Clipped => break,
///         // schema_enforcement_failed: the output never matched the output
///         // format or a strict tool's schema. Discard it whole.
///         Disposition::Discard => break,
///         // A stop reason newer than this crate: hand back rather than
///         // guess.
///         Disposition::Other => break,
///         // A summary (or a failed one), which only a prompt that asks for
///         // compaction gets: not a turn.
///         Disposition::Compaction => break,
///         // tool_use, or pause_turn (a server tool still running; resending
///         // resumes it): seat the turn, then answer its client calls, if
///         // any, in one user turn (results must lead it). The content's
///         // calls, raw: `response.tool_uses()` is gated on `tool_use`, so
///         // misses a paused turn's and a turn inferred without a reason.
///         Disposition::Paused | Disposition::ToolUse => {
///             let content = &response.inner.content;
///             let calls: Vec<_> = content.tool_uses().cloned().collect();
///             // Stopped for a call and made none, as a compaction on demand
///             // that called a tool and wrote no summary: a resend would
///             // only try it again.
///             if response.disposition().is_tool_use() && calls.is_empty() {
///                 break;
///             }
///             // The turn goes on in the container its code ran in: a
///             // programmatic call's result is refused without the id.
///             if let Some(ran_in) = &response.container {
///                 let container = prompt.container.get_or_insert_default();
///                 container.id = Some(ran_in.id.clone());
///             }
///             prompt.seat_with(response, &mut pending)?;
///             if calls.is_empty() {
///                 continue;
///             }
///             let mut results = Vec::with_capacity(calls.len());
///             for call in calls {
///                 results.push(Block::from(toolbox.call(call).await));
///             }
///             prompt.seat_with((Role::User, results), &mut pending)?;
///         }
///         // end_turn / stop_sequence / refusal: seat it and hand back —
///         // unless it's empty (the API rejects an empty turn) or cuts a call
///         // short: a refusal or a stop sequence can leave a `tool_use`
///         // half-made, a refusal a server tool too, and a finished turn's
///         // calls never run. Drop such a turn whole; stripping the calls
///         // could strand a server tool.
///         Disposition::Done => {
///             let turn = &response.inner;
///             let usable = !turn.content.is_empty()
///                 && turn.content.tool_uses().next().is_none()
///                 && turn.unfinished_server_tool_uses().next().is_none();
///             if usable {
///                 prompt.seat_with(response, &mut pending)?;
///             }
///             break;
///         }
///         // A disposition newer than this code: as for `Other`.
///         _ => break,
///     }
/// }
///
/// // A paused turn left in flight — out of rounds, clipped or dropped while
/// // resuming it — admits only its continuation: pop it before a user turn
/// // follows. (It is one message: continuations merge into it.)
/// let in_flight = |turn: &misanthropic::prompt::message::Message| {
///     turn.unfinished_server_tool_uses().next().is_some()
/// };
/// if prompt.messages.last().is_some_and(in_flight) {
///     prompt.messages.pop();
/// }
/// # Ok(())
/// # }
/// ```
///
/// [`Prompt::seat_with`]: crate::Prompt::seat_with
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, derive_more::IsVariant)]
#[cfg_attr(test, derive(strum::VariantNames))]
#[non_exhaustive]
pub enum Disposition {
    /// [`PauseTurn`](StopReason::PauseTurn): a server tool is still running.
    /// Seat the turn (answering any client calls it makes — [programmatic
    /// tool calling]) and resend to resume it; abandoning it means dropping
    /// the whole paused turn.
    ///
    /// Or [`Compaction`](StopReason::Compaction), at a
    /// [`Compact`](crate::prompt::Compact) edit's threshold: seat the turn
    /// and resend, likewise.
    ///
    /// On a [resumable](crate::Prompt::resumable) prompt, continue with
    /// [`Prompt::resume`](crate::Prompt::resume) instead of seating the turn:
    /// the API refuses to go on from it without its token. Don't answer its
    /// client calls yet, but all of the turn's once it stops at
    /// [`ToolUse`](Self::ToolUse).
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    Paused,
    /// [`MaxTokens`](StopReason::MaxTokens),
    /// [`ServerTimeout`](StopReason::ServerTimeout) or
    /// [`ModelContextWindowExceeded`](StopReason::ModelContextWindowExceeded):
    /// the turn is incomplete. A [resumable](crate::Prompt::resumable) one
    /// may go on: try [`Prompt::resume`](crate::Prompt::resume) first.
    /// A call it clips keeps only its completed arguments — the one in
    /// progress is dropped whole, leaving valid JSON missing arguments — and,
    /// streamed, its block never closes. Never seat the turn or dispatch its
    /// calls. Which limit clipped it is in the
    /// [`stop_reason`](Message::stop_reason): a higher `max_tokens` cures
    /// the first, only a shorter input the last.
    Clipped,
    /// [`SchemaEnforcementFailed`](StopReason::SchemaEnforcementFailed): the
    /// output never matched the schema of the output format or a strict
    /// tool. The content can be empty or cut short. Never seat the turn,
    /// parse it or dispatch its calls: discard it whole, and treat it as an
    /// error.
    Discard,
    /// [`Other`](StopReason::Other): a stop reason this crate doesn't know,
    /// so nothing says whether the turn is whole. Don't seat it, parse it or
    /// dispatch its calls unless you know the reason by its
    /// [`stop_reason`](Message::stop_reason).
    Other,
    /// The API stopped at a [compaction], and the response is not a turn to
    /// go on from. Never seat it and resend, which would only compact again:
    ///
    /// - The answer to a [`Compaction`](crate::prompt::Compaction) request:
    ///   replace the messages it summarizes with it.
    /// - A [`Compact`](crate::prompt::Compact) edit that wrote no summary
    ///   (its block's `content` is `None`; the
    ///   [`stop_reason`](Message::stop_reason) is a `refusal` if safeguards
    ///   blocked it): nothing was compacted, so keep the messages.
    ///
    /// [`Content::compaction_summary`] tells them apart.
    ///
    /// A [`Compaction`](crate::prompt::Compaction) request that failed has no
    /// block to tell it by, only empty content: it is what its
    /// [`stop_reason`](Message::stop_reason) makes it, [`Done`](Self::Done),
    /// [`Clipped`](Self::Clipped) or [`ToolUse`](Self::ToolUse).
    ///
    /// [compaction]: crate::prompt::context
    /// [`Content::compaction_summary`]: crate::prompt::message::Content::compaction_summary
    Compaction,
    /// A complete turn carrying client tool calls
    /// ([`ToolUse`](StopReason::ToolUse)) — see [`Message::tool_uses`].
    /// Also inferred when a provider reports no stop reason but the turn
    /// calls tools — which trusts the provider: a transport that omits
    /// `stop_reason` on a truncated turn bypasses the
    /// [`Clipped`](Self::Clipped) guard. Transports (and mocks) should always
    /// set it. An inferred turn's calls are its content's
    /// ([`Content::tool_uses`]): [`Message::tool_uses`] is gated on the
    /// reported stop reason.
    ///
    /// If the turn [holds something unknown](Message::has_unknown), that may
    /// be a call too, or part of one: run none, as you couldn't answer them
    /// all.
    ///
    /// If it has no call, nor the paused turn it continues, don't seat it or
    /// resend: the answer to a [`Compaction`](crate::prompt::Compaction)
    /// request [without a summary] can be one.
    ///
    /// [without a summary]: <https://platform.claude.com/docs/en/build-with-claude/compaction-on-demand>
    /// [`Content::tool_uses`]: crate::prompt::message::Content::tool_uses
    ToolUse,
    /// Quiescent: [`EndTurn`](StopReason::EndTurn),
    /// [`StopSequence`](StopReason::StopSequence) or
    /// [`Refusal`](StopReason::Refusal) (which hands back like any finished
    /// turn), or no stop reason and no tool calls. Hand control back — and
    /// never run client calls such a turn still carries, nor seat a turn
    /// that carries them or leaves a server tool in flight: a refusal can
    /// cut either short, and a stop sequence matched inside a call's input
    /// closes it truncated (valid JSON, an argument's value cut off at the
    /// match).
    /// Nor an empty one, such as the answer to a
    /// [pre-warm](Message::is_prewarm): the API rejects an empty turn.
    Done,
}

/// Object-type discriminator on a response [`Message`]. Always
/// [`Kind::Message`].
#[derive(
    Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "MessageKind"))]
pub enum Kind {
    /// A message.
    #[default]
    Message,
}

/// Structured detail about why a [`Message`] stopped — the `stop_details`
/// field, populated when [`Message::stop_reason`] is
/// [`Refusal`](StopReason::Refusal) (see [refusals]), and on every stop of a
/// [resumable](crate::Prompt::resumable) request.
///
/// [refusals]: <https://platform.claude.com/docs/en/test-and-evaluate/strengthen-guardrails/handle-streaming-refusals>
#[derive(Clone, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StopDetails {
    /// Repeats [`Message::stop_reason`]. `None` in details that were made
    /// here, or saved before the crate kept it.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<StopReason>,
    /// What was refused; `null` when the refusal maps to no named category.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<RefusalCategory>,
    /// Human-readable explanation of the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<Cow<'static, str>>,
    /// A model to retry the refused request on, when one of its
    /// [`fallbacks`](crate::Prompt::fallbacks) could not run. A hint: the
    /// request might not be valid for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_model: Option<model::Model>,
    /// Token for a [fallback credit]: a retry of the refused request on
    /// another model that doesn't pay to cache the prompt again. Send it with
    /// [`Prompt::fallback_credit_token`].
    ///
    /// [`Prompt::fallback_credit_token`]: crate::Prompt::fallback_credit_token
    /// [fallback credit]: <https://platform.claude.com/docs/en/build-with-claude/fallback-credit>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_credit_token: Option<Cow<'static, str>>,
    /// Whether the retry may continue the refused response, by sending its
    /// content back too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_has_prefill_claim: Option<bool>,
    /// Whether the turn can be resumed. See
    /// [`Message::resumption_token`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumption: Option<ResumptionStatus>,
}

/// Shows only the length of the
/// [`fallback_credit_token`](StopDetails::fallback_credit_token), as
/// [`ResumptionToken`] does of its own.
impl std::fmt::Debug for StopDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            kind,
            category,
            explanation,
            recommended_model,
            fallback_credit_token,
            fallback_has_prefill_claim,
            resumption,
        } = self;
        let token = fallback_credit_token.as_ref().map(|t| t.len());
        f.debug_struct("StopDetails")
            .field("kind", kind)
            .field("category", category)
            .field("explanation", explanation)
            .field("recommended_model", recommended_model)
            .field(
                "fallback_credit_token",
                &token.map(|len| format!("<{len} bytes>")),
            )
            .field("fallback_has_prefill_claim", fallback_has_prefill_claim)
            .field("resumption", resumption)
            .finish()
    }
}

impl StopDetails {
    /// Set the refusal [`category`](Self::category).
    pub fn category(mut self, category: impl Into<RefusalCategory>) -> Self {
        self.category = Some(category.into());
        self
    }

    /// Set the [`explanation`](Self::explanation).
    pub fn explanation(
        mut self,
        explanation: impl Into<Cow<'static, str>>,
    ) -> Self {
        self.explanation = Some(explanation.into());
        self
    }

    /// Set the [`kind`](Self::kind): the message's stop reason.
    pub fn kind(mut self, stop_reason: StopReason) -> Self {
        self.kind = Some(stop_reason);
        self
    }

    /// Set the [`recommended_model`](Self::recommended_model).
    pub fn recommended_model(mut self, model: impl Into<model::Model>) -> Self {
        self.recommended_model = Some(model.into());
        self
    }

    /// Set the [`fallback_credit_token`](Self::fallback_credit_token), and
    /// whether it [covers the content](Self::fallback_has_prefill_claim).
    pub fn fallback_credit(
        mut self,
        token: impl Into<Cow<'static, str>>,
        has_prefill_claim: bool,
    ) -> Self {
        self.fallback_credit_token = Some(token.into());
        self.fallback_has_prefill_claim = Some(has_prefill_claim);
        self
    }

    /// Set whether the turn can be [resumed](Self::resumption).
    pub fn resumption(mut self, status: ResumptionStatus) -> Self {
        self.resumption = Some(status);
        self
    }
}

/// What a [`Refusal`](StopReason::Refusal) is about. How to [handle each]
/// depends on it, and benign requests can trigger any of them.
///
/// [handle each]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/reference/categories>
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum RefusalCategory {
    /// Cyber harm.
    Cyber,
    /// Biological harm.
    Bio,
    /// Work that could speed up frontier AI development.
    FrontierLlm,
    /// Asking the model to put its reasoning in the output. Change the
    /// prompt, and use [`Prompt::thinking`](crate::Prompt::thinking).
    ReasoningExtraction,
    /// An area determined to be harmful.
    GeneralHarms,
    /// Breaking cryptography in wide use.
    Cryptanalysis,
    /// A category this crate doesn't know, by its wire name.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

impl RefusalCategory {
    /// The category's name on the wire.
    pub fn name(&self) -> &str {
        match self {
            Self::Cyber => "cyber",
            Self::Bio => "bio",
            Self::FrontierLlm => "frontier_llm",
            Self::ReasoningExtraction => "reasoning_extraction",
            Self::GeneralHarms => "general_harms",
            Self::Cryptanalysis => "cryptanalysis",
            Self::Other(name) => name,
        }
    }
}

impl std::fmt::Display for RefusalCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// The category a wire name stands for.
impl<T> From<T> for RefusalCategory
where
    T: Into<Cow<'static, str>>,
{
    fn from(name: T) -> Self {
        let name = name.into();
        match name.as_ref() {
            "cyber" => Self::Cyber,
            "bio" => Self::Bio,
            "frontier_llm" => Self::FrontierLlm,
            "reasoning_extraction" => Self::ReasoningExtraction,
            "general_harms" => Self::GeneralHarms,
            "cryptanalysis" => Self::Cryptanalysis,
            _ => Self::Other(name),
        }
    }
}

/// Whether a [resumable](crate::Prompt::resumable) turn can go on after it
/// stopped, in [`StopDetails::resumption`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ResumptionStatus {
    /// Yes: see [`Prompt::resume`](crate::Prompt::resume).
    #[non_exhaustive]
    Available {
        /// The token to continue with.
        token: ResumptionToken,
    },
    /// It was refused, and [another model] can take it over within five
    /// minutes: send the token with [`Prompt::resumption`], another
    /// [`model`](crate::Prompt::model) and no
    /// [`fallbacks`](crate::Prompt::fallbacks).
    ///
    /// [another model]: <https://platform.claude.com/docs/en/build-with-claude/resumption-refusals#retry-on-another-model>
    /// [`Prompt::resumption`]: crate::Prompt::resumption
    #[non_exhaustive]
    AvailableOnOtherModel {
        /// The token to hand over with.
        token: ResumptionToken,
    },
    /// No. [Common causes] are a short response, a strict tool, an output
    /// format, or an older model.
    ///
    /// [Common causes]: <https://platform.claude.com/docs/en/build-with-claude/resumption-requests#stops-with-no-token>
    Unavailable,
    /// A status this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

impl ResumptionStatus {
    /// [`Available`](Self::Available), with this token.
    pub fn available(token: impl Into<ResumptionToken>) -> Self {
        Self::Available {
            token: token.into(),
        }
    }

    /// [`AvailableOnOtherModel`](Self::AvailableOnOtherModel), with this
    /// token.
    pub fn available_on_other_model(token: impl Into<ResumptionToken>) -> Self {
        Self::AvailableOnOtherModel {
            token: token.into(),
        }
    }
}

/// Usage statistics from the API. This is used in multiple contexts, not just
/// for messages.
///
/// The numeric token counters live in [`counts`](Self::counts) (flattened on
/// the wire) and are re-exposed here via `Deref`, so `usage.input_tokens`
/// reads through. `Usage` itself is not `Copy` — the API also reports
/// `service_tier`/`inference_geo` strings here, which arguably belong on the
/// parent response but are out of our control — so downstream code that wants
/// cheap copyable counters should take `usage.counts` ([`TokenCounts`]).
///
/// Adding (`+`) sums *separate* requests: the counts add up, the `iterations`
/// are joined, and of the rest the right-hand value, if set, wins.
///
/// A stream's [`MessageDelta`](crate::stream::Event::MessageDelta) usage is
/// cumulative for the turn, so assembly replaces rather than adds.
#[derive(
    Clone,
    Debug,
    Serialize,
    Deserialize,
    Default,
    derive_more::Deref,
    derive_more::DerefMut,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(default)]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct Usage {
    /// The numeric token counters, `Copy` — see [`TokenCounts`].
    #[serde(flatten)]
    #[deref]
    #[deref_mut]
    pub counts: TokenCounts,
    /// Capacity tier that served the request: `"standard"`, `"priority"`, or
    /// `"batch"`. Distinct from the *requested*
    /// [`ServiceTier`](crate::prompt::ServiceTier) (`auto`/`standard_only`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<Cow<'static, str>>,
    /// Region that served the request, e.g. `"us"`, `"eu"`, or
    /// `"not_available"`. Distinct from the *requested*
    /// [`InferenceGeo`](crate::prompt::InferenceGeo) constraint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_geo: Option<Cow<'static, str>>,
    /// The [`Speed`] the request ran at. Opus 4.6 accepts
    /// [`Speed::Fast`] with [`Beta::FastMode`](crate::Beta::FastMode) but
    /// runs at [`Speed::Standard`], and says so here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<Speed>,
    /// The usage of each attempt or step, when the API breaks it down: with
    /// [`Prompt::fallbacks`](crate::Prompt::fallbacks), a [compaction] flag,
    /// and more. The [`counts`](Self::counts) leave some of them out;
    /// [`Self::billed`] adds those.
    ///
    /// [compaction]: crate::prompt::context
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iterations: Option<Vec<Iteration>>,
    /// What became of the request's
    /// [`fallback_credit_token`](crate::Prompt::fallback_credit_token), when
    /// it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_credit: Option<FallbackCreditUsage>,
}

/// The numeric token counters of [`Usage`], flattened on the wire and
/// re-exposed on `Usage` via `Deref`. Split out so the counters stay `Copy`
/// for cheap accumulation even though `Usage` carries strings.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(from = "CountsRepr", into = "CountsRepr")]
#[non_exhaustive]
pub struct TokenCounts {
    /// Number of input tokens used. Zero, and
    /// [not a count](Self::input_tokens_reported), where the API sent `null`.
    pub input_tokens: u64,
    /// Number of input tokens used to create the cache entry.
    pub cache_creation_input_tokens: Option<u64>,
    /// Cache-write breakdown by TTL. Sent on message-level usage (e.g.
    /// `message_start`); absent on `message_delta` usage. So `None` on a
    /// streamed message whose delta has another total and no
    /// [`iterations`](Usage#structfield.iterations) to break it down.
    pub cache_creation: Option<CacheCreation>,
    /// Number of input tokens read from the cache.
    pub cache_read_input_tokens: Option<u64>,
    /// Number of output tokens generated.
    pub output_tokens: u64,
    /// Breakdown of [`output_tokens`](Self::output_tokens) — see
    /// [`OutputTokensDetails`].
    pub output_tokens_details: Option<OutputTokensDetails>,
    /// Server-tool invocation counts (e.g. web searches), when any server tool
    /// ran. See [`ServerMethodDef`](crate::tool::ServerMethodDef).
    pub server_tool_use: Option<ServerToolUsage>,
    /// Whether `input_tokens` was `null`. Of no account once it isn't zero.
    pub(crate) input_tokens_null: bool,
}

/// [`TokenCounts`] on the wire.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "TokenCounts"))]
struct CountsRepr {
    /// Number of input tokens used; `null` if this event doesn't report it.
    #[serde(default = "zero")]
    input_tokens: Option<u64>,
    /// Number of input tokens used to create the cache entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_creation_input_tokens: Option<u64>,
    /// Cache-write breakdown by TTL.
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_creation: Option<CacheCreation>,
    /// Number of input tokens read from the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_read_input_tokens: Option<u64>,
    /// Number of output tokens generated.
    output_tokens: u64,
    /// Breakdown of the output tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    output_tokens_details: Option<OutputTokensDetails>,
    /// Server-tool invocation counts, when any server tool ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    server_tool_use: Option<ServerToolUsage>,
}

/// An omitted `input_tokens` reads as a zero, as it always has.
fn zero() -> Option<u64> {
    Some(0)
}

impl From<CountsRepr> for TokenCounts {
    fn from(counts: CountsRepr) -> Self {
        let CountsRepr {
            input_tokens,
            cache_creation_input_tokens,
            cache_creation,
            cache_read_input_tokens,
            output_tokens,
            output_tokens_details,
            server_tool_use,
        } = counts;
        Self {
            input_tokens: input_tokens.unwrap_or_default(),
            cache_creation_input_tokens,
            cache_creation,
            cache_read_input_tokens,
            output_tokens,
            output_tokens_details,
            server_tool_use,
            input_tokens_null: input_tokens.is_none(),
        }
    }
}

impl From<TokenCounts> for CountsRepr {
    fn from(counts: TokenCounts) -> Self {
        Self {
            input_tokens: counts
                .input_tokens_reported()
                .then_some(counts.input_tokens),
            cache_creation_input_tokens: counts.cache_creation_input_tokens,
            cache_creation: counts.cache_creation,
            cache_read_input_tokens: counts.cache_read_input_tokens,
            output_tokens: counts.output_tokens,
            output_tokens_details: counts.output_tokens_details,
            server_tool_use: counts.server_tool_use,
        }
    }
}

#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for TokenCounts {
    fn schema_name() -> Cow<'static, str> {
        CountsRepr::schema_name()
    }

    fn schema_id() -> Cow<'static, str> {
        CountsRepr::schema_id()
    }

    fn json_schema(
        generator: &mut schemars::SchemaGenerator,
    ) -> schemars::Schema {
        CountsRepr::json_schema(generator)
    }
}

impl TokenCounts {
    /// Whether [`input_tokens`](Self::input_tokens) is a count. It isn't in a
    /// [`MessageDelta`](crate::stream::Event::MessageDelta) that has `null`
    /// there, for "not reported in this event". An assembled message keeps
    /// the count from its start.
    pub fn input_tokens_reported(&self) -> bool {
        self.input_tokens != 0 || !self.input_tokens_null
    }

    /// The two counters every completion has. The optional details stay
    /// `None`; set the ones you have, and [`Usage`] is a `.into()` away.
    ///
    /// ```rust
    /// # use misanthropic::response::{TokenCounts, Usage};
    /// let usage: Usage = TokenCounts::new(12, 340)
    ///     .cache_read_input_tokens(2048)
    ///     .into();
    /// ```
    pub fn new(input_tokens: u64, output_tokens: u64) -> Self {
        Self {
            input_tokens,
            output_tokens,
            ..Default::default()
        }
    }

    /// Set
    /// [`cache_creation_input_tokens`](Self::cache_creation_input_tokens).
    pub fn cache_creation_input_tokens(
        mut self,
        tokens: impl Into<Option<u64>>,
    ) -> Self {
        self.cache_creation_input_tokens = tokens.into();
        self
    }

    /// Set the [`cache_creation`](Self::cache_creation) breakdown.
    pub fn cache_creation(
        mut self,
        breakdown: impl Into<Option<CacheCreation>>,
    ) -> Self {
        self.cache_creation = breakdown.into();
        self
    }

    /// Set [`cache_read_input_tokens`](Self::cache_read_input_tokens).
    pub fn cache_read_input_tokens(
        mut self,
        tokens: impl Into<Option<u64>>,
    ) -> Self {
        self.cache_read_input_tokens = tokens.into();
        self
    }

    /// Set [`output_tokens_details`](Self::output_tokens_details).
    pub fn output_tokens_details(
        mut self,
        details: impl Into<Option<OutputTokensDetails>>,
    ) -> Self {
        self.output_tokens_details = details.into();
        self
    }

    /// Set [`server_tool_use`](Self::server_tool_use).
    pub fn server_tool_use(
        mut self,
        usage: impl Into<Option<ServerToolUsage>>,
    ) -> Self {
        self.server_tool_use = usage.into();
        self
    }

    /// Fold a `message_delta`'s counts over `message_start`'s. They are
    /// cumulative, not increments: each counter the delta reports replaces
    /// ours, and one it omits (`None`, or a zero `u64` — older deltas sent
    /// only `output_tokens`) keeps ours. So does the TTL breakdown, which
    /// deltas don't carry, unless it is of another total.
    pub(crate) fn apply_delta(&mut self, delta: Self) {
        let reported = |count: u64| (count != 0).then_some(count);
        let total = delta.cache_creation_input_tokens;
        let same = total.is_none() || total == self.cache_creation_input_tokens;
        *self = Self {
            input_tokens: reported(delta.input_tokens)
                .unwrap_or(self.input_tokens),
            input_tokens_null: self.input_tokens_null
                && delta.input_tokens_null,
            cache_creation_input_tokens: delta
                .cache_creation_input_tokens
                .or(self.cache_creation_input_tokens),
            cache_creation: delta
                .cache_creation
                .or(self.cache_creation.filter(|_| same)),
            cache_read_input_tokens: delta
                .cache_read_input_tokens
                .or(self.cache_read_input_tokens),
            output_tokens: reported(delta.output_tokens)
                .unwrap_or(self.output_tokens),
            output_tokens_details: delta
                .output_tokens_details
                .or(self.output_tokens_details),
            server_tool_use: delta.server_tool_use.or(self.server_tool_use),
        };
    }
}

/// The `output_tokens_details` object in [`TokenCounts`]: how many of the
/// output tokens were thinking. On the wire in both paths (the non-streaming
/// `usage` and the final `message_delta` usage; captured live on Opus 4.8,
/// 2026-06-12) even with thinking off, as an explicit `{"thinking_tokens": 0}`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(default)]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct OutputTokensDetails {
    /// Number of output tokens spent thinking.
    pub thinking_tokens: u64,
}

impl OutputTokensDetails {
    /// A breakdown with this many
    /// [`thinking_tokens`](Self::thinking_tokens).
    pub fn new(thinking_tokens: u64) -> Self {
        Self { thinking_tokens }
    }
}

impl std::ops::Add<OutputTokensDetails> for OutputTokensDetails {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            thinking_tokens: self
                .thinking_tokens
                .saturating_add(rhs.thinking_tokens),
        }
    }
}

/// Cache-write token counts broken down by TTL — the `cache_creation` object
/// in [`Usage`], the per-TTL detail behind
/// [`TokenCounts::cache_creation_input_tokens`].
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(default)]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CacheCreation {
    /// Input tokens written to the 5-minute-TTL cache.
    pub ephemeral_5m_input_tokens: u64,
    /// Input tokens written to the 1-hour-TTL cache.
    pub ephemeral_1h_input_tokens: u64,
}

impl CacheCreation {
    /// Set the tokens written to the 5-minute cache.
    pub fn ephemeral_5m_input_tokens(mut self, tokens: u64) -> Self {
        self.ephemeral_5m_input_tokens = tokens;
        self
    }

    /// Set the tokens written to the 1-hour cache.
    pub fn ephemeral_1h_input_tokens(mut self, tokens: u64) -> Self {
        self.ephemeral_1h_input_tokens = tokens;
        self
    }
}

/// Per-request counts of [`ServerMethodDef`](crate::tool::ServerMethodDef) invocations,
/// reported in [`TokenCounts::server_tool_use`].
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(default)]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ServerToolUsage {
    /// Number of web searches performed.
    pub web_search_requests: u64,
    /// Number of [web fetches](crate::tool::ServerMethodDef::web_fetch) performed.
    #[serde(default)]
    pub web_fetch_requests: u64,
    /// Number of [tool-search](crate::tool::ServerMethodDef::tool_search_regex)
    /// queries performed.
    ///
    /// **As of 2026-06-10 the API does not populate this.** The documented
    /// `tool_search_requests` key is absent from the wire entirely (verified
    /// by `curl`, re-confirmed by the #78 stream captures), so this is `None`
    /// even on a turn where a tool search demonstrably ran. Count
    /// [`ToolSearchToolResult`](crate::prompt::message::Block::ToolSearchToolResult)
    /// blocks for a reliable signal. See [#72]. (Filed upstream as a docs/wire
    /// discrepancy; the field stays so it Just Works if the API starts sending
    /// it.)
    ///
    /// [#72]: <https://github.com/mdegans/misanthropic/issues/72>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_search_requests: Option<u64>,
    /// Number of [code executions]. Only an example in Anthropic's guide has
    /// it: it is in neither the API reference nor any response captured with
    /// the tool in use, so expect `None`.
    ///
    /// [code executions]: crate::tool::ServerMethodDef::code_execution
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_execution_requests: Option<u64>,
}

impl ServerToolUsage {
    /// Set the number of web searches.
    pub fn web_search_requests(mut self, n: u64) -> Self {
        self.web_search_requests = n;
        self
    }

    /// Set the number of web fetches.
    pub fn web_fetch_requests(mut self, n: u64) -> Self {
        self.web_fetch_requests = n;
        self
    }

    /// Set the number of tool searches.
    pub fn tool_search_requests(mut self, n: impl Into<Option<u64>>) -> Self {
        self.tool_search_requests = n.into();
        self
    }

    /// Set the number of code executions.
    pub fn code_execution_requests(
        mut self,
        n: impl Into<Option<u64>>,
    ) -> Self {
        self.code_execution_requests = n.into();
        self
    }
}

impl std::ops::Add<ServerToolUsage> for ServerToolUsage {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            web_search_requests: self
                .web_search_requests
                .saturating_add(rhs.web_search_requests),
            web_fetch_requests: self
                .web_fetch_requests
                .saturating_add(rhs.web_fetch_requests),
            tool_search_requests: self
                .tool_search_requests
                .map(|c| {
                    c.saturating_add(rhs.tool_search_requests.unwrap_or(0))
                })
                .or(rhs.tool_search_requests),
            code_execution_requests: self
                .code_execution_requests
                .map(|c| {
                    c.saturating_add(rhs.code_execution_requests.unwrap_or(0))
                })
                .or(rhs.code_execution_requests),
        }
    }
}

impl Usage {
    /// Set the [`service_tier`](Self::service_tier) that served the request.
    pub fn service_tier(mut self, tier: impl Into<Cow<'static, str>>) -> Self {
        self.service_tier = Some(tier.into());
        self
    }

    /// Set the [`inference_geo`](Self::inference_geo) that served the
    /// request.
    pub fn inference_geo(mut self, geo: impl Into<Cow<'static, str>>) -> Self {
        self.inference_geo = Some(geo.into());
        self
    }

    /// Set the usage of each attempt or step, its
    /// [`iterations`](Self#structfield.iterations).
    pub fn iterations(
        mut self,
        steps: impl IntoIterator<Item = Iteration>,
    ) -> Self {
        self.iterations = Some(steps.into_iter().collect());
        self
    }

    /// Set the [`speed`](Self#structfield.speed) the request ran at.
    pub fn speed(mut self, speed: Speed) -> Self {
        self.speed = Some(speed);
        self
    }

    /// Every token the request used: the [`counts`](Self::counts), plus the
    /// steps in [`iterations`](Self::iterations) that the API leaves out of
    /// them:
    ///
    /// - [`Compaction`](IterationKind::Compaction)s,
    /// - [`AdvisorMessage`](IterationKind::AdvisorMessage)s,
    /// - with [fallbacks], the attempts of the models that declined.
    ///
    /// For cost, not for the length of the context. An upper bound: a model
    /// that declined [before any output] is not billed in every category,
    /// and its tokens are reported (and counted here) all the same. And one
    /// total, though each model has its own prices: to price a turn that more
    /// than one ran, go by the [`model`](Iteration::model) of each step.
    ///
    /// [fallbacks]: crate::Prompt::fallbacks
    /// [before any output]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/pricing#rates>
    pub fn billed(&self) -> TokenCounts {
        self.steps(false)
            .fold(self.counts, |total, step| total + step.counts)
    }

    /// The [`iterations`](Self::iterations) that are, or aren't, `counted` in
    /// the [`counts`](Self::counts).
    fn steps(&self, counted: bool) -> impl Iterator<Item = &Iteration> {
        let steps = || self.iterations.iter().flatten();
        let fell_back =
            steps().any(|step| step.kind == IterationKind::FallbackMessage);
        steps().filter(move |step| {
            let left_out =
                match step.kind {
                    IterationKind::Compaction
                    | IterationKind::AdvisorMessage => true,
                    // Before a fallback, an attempt that declined, which names
                    // its model. (Usages can be added up: a step without one is
                    // of another request, already in its counts.)
                    IterationKind::Message => fell_back && step.model.is_some(),
                    IterationKind::FallbackMessage
                    | IterationKind::Other(_) => false,
                };
            left_out != counted
        })
    }

    /// The breakdown by TTL of the [`counts`](Self::counts)' cache writes, as
    /// far as the [`iterations`](Self::iterations) have it: `None` unless it
    /// adds up.
    fn cache_creation_by_step(&self) -> Option<CacheCreation> {
        let total = self.counts.cache_creation_input_tokens?;
        self.steps(true)
            .filter_map(|step| step.counts.cache_creation)
            .reduce(|a, b| a + b)
            .filter(|sum| {
                let CacheCreation {
                    ephemeral_5m_input_tokens: five,
                    ephemeral_1h_input_tokens: hour,
                } = sum;
                five.checked_add(*hour) == Some(total)
            })
    }

    /// `TokenCounts::apply_delta`, keeping what else the delta omits.
    pub(crate) fn apply_delta(&mut self, delta: Self) {
        let counts = delta.counts;
        let had_breakdown = self.counts.cache_creation.is_some();
        self.counts.apply_delta(counts);
        // With a breakdown to vouch for it, a zero is a count: a turn that is
        // only a compaction replaces the start's tokens with none.
        // A `null` isn't one, whatever comes with it.
        if delta.iterations.is_some() {
            if counts.input_tokens_reported() {
                self.counts.input_tokens = counts.input_tokens;
            }
            self.counts.output_tokens = counts.output_tokens;
        }
        self.iterations = delta.iterations.or(self.iterations.take());
        if had_breakdown && self.counts.cache_creation.is_none() {
            self.counts.cache_creation = self.cache_creation_by_step();
        }
        self.fallback_credit =
            delta.fallback_credit.or(self.fallback_credit.take());
        self.speed = delta.speed.or(self.speed.take());
        self.service_tier = delta.service_tier.or(self.service_tier.take());
        self.inference_geo = delta.inference_geo.or(self.inference_geo.take());
    }
}

impl std::ops::Add<Usage> for Usage {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            counts: self.counts + rhs.counts,
            // Not counts — later (more final) values win.
            service_tier: rhs.service_tier.or(self.service_tier),
            inference_geo: rhs.inference_geo.or(self.inference_geo),
            speed: rhs.speed.or(self.speed),
            fallback_credit: rhs.fallback_credit.or(self.fallback_credit),
            iterations: match (self.iterations, rhs.iterations) {
                (Some(a), Some(b)) => Some([a, b].concat()),
                (a, b) => a.or(b),
            },
        }
    }
}

/// Counts are the server's word, so a sum past [`u64::MAX`] stays there: it
/// neither panics nor wraps to a small bill.
impl std::ops::Add<TokenCounts> for TokenCounts {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            input_tokens: self.input_tokens.saturating_add(rhs.input_tokens),
            input_tokens_null: !self.input_tokens_reported()
                && !rhs.input_tokens_reported(),
            cache_creation_input_tokens: self
                .cache_creation_input_tokens
                .map(|c| {
                    c.saturating_add(
                        rhs.cache_creation_input_tokens.unwrap_or(0),
                    )
                })
                .or(rhs.cache_creation_input_tokens),
            cache_creation: match (self.cache_creation, rhs.cache_creation) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            },
            cache_read_input_tokens: self
                .cache_read_input_tokens
                .map(|c| {
                    c.saturating_add(rhs.cache_read_input_tokens.unwrap_or(0))
                })
                .or(rhs.cache_read_input_tokens),
            output_tokens: self.output_tokens.saturating_add(rhs.output_tokens),
            output_tokens_details: match (
                self.output_tokens_details,
                rhs.output_tokens_details,
            ) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            },
            server_tool_use: match (self.server_tool_use, rhs.server_tool_use) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            },
        }
    }
}

impl std::ops::AddAssign<TokenCounts> for TokenCounts {
    fn add_assign(&mut self, rhs: TokenCounts) {
        *self = *self + rhs;
    }
}

impl From<TokenCounts> for Usage {
    fn from(counts: TokenCounts) -> Self {
        Self {
            counts,
            ..Default::default()
        }
    }
}

impl std::ops::Add<CacheCreation> for CacheCreation {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            ephemeral_5m_input_tokens: self
                .ephemeral_5m_input_tokens
                .saturating_add(rhs.ephemeral_5m_input_tokens),
            ephemeral_1h_input_tokens: self
                .ephemeral_1h_input_tokens
                .saturating_add(rhs.ephemeral_1h_input_tokens),
        }
    }
}

impl std::ops::AddAssign<Usage> for Usage {
    fn add_assign(&mut self, rhs: Usage) {
        *self = std::mem::take(self) + rhs;
    }
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for Message {
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        self.inner.markdown_events_custom(options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_execution_requests_round_trip_and_add_up() {
        let json = r#"{"web_search_requests":0,"web_fetch_requests":0,"code_execution_requests":1}"#;
        let usage: ServerToolUsage = crate::utils::roundtrip(json);
        let none = ServerToolUsage::default();
        assert_eq!((usage + none).code_execution_requests, Some(1));
        assert_eq!((none + usage).code_execution_requests, Some(1));
        assert_eq!((usage + usage).code_execution_requests, Some(2));
        assert_eq!(usage, none.code_execution_requests(1));
    }

    /// A server can send any number: none panics, or adds up to a small bill.
    #[test]
    fn absurd_counts_add_up_to_the_most() {
        let counts = r#""input_tokens":18446744073709551615,
            "output_tokens":18446744073709551615,
            "cache_creation_input_tokens":18446744073709551615,
            "cache_read_input_tokens":18446744073709551615,
            "cache_creation":{"ephemeral_5m_input_tokens":18446744073709551615,
                "ephemeral_1h_input_tokens":18446744073709551615},
            "output_tokens_details":{"thinking_tokens":18446744073709551615}"#;
        let calls: ServerToolUsage = serde_json::from_str(&format!(
            r#"{{"web_search_requests":{0},"web_fetch_requests":{0},
                "tool_search_requests":{0},"code_execution_requests":{0}}}"#,
            u64::MAX
        ))
        .unwrap();
        assert_eq!(calls + calls, calls);

        let usage: Usage = serde_json::from_str(&format!(
            r#"{{{counts},"iterations":[{{"type":"compaction",{counts}}}]}}"#
        ))
        .unwrap();
        assert_eq!(usage.billed(), usage.counts);
        assert_eq!((usage.clone() + usage.clone()).counts, usage.counts);

        // As a stream has it: the breakdown, taken from the steps, is dropped
        // as it doesn't add up.
        let delta: Usage = serde_json::from_str(
            r#"{"output_tokens":1,"cache_creation_input_tokens":1,
                "iterations":[{"type":"message","input_tokens":1,
                    "output_tokens":1,"cache_creation":{
                    "ephemeral_5m_input_tokens":18446744073709551615,
                    "ephemeral_1h_input_tokens":2}}]}"#,
        )
        .unwrap();
        let mut streamed = usage;
        streamed.apply_delta(delta);
        assert_eq!(streamed.counts.cache_creation, None);
    }

    // FIXME: This is Copilot generated JSON. It should be replaced with actual
    // response JSON, however this is pretty close to what the actual JSON looks
    // like.
    pub const RESPONSE_JSON: &str = r#"{
    "content": [
        {
        "text": "Hi! My name is Claude.",
        "type": "text"
        }
    ],
    "id": "msg_013Zva2CMHLNnXjNJJKqJ2EF",
    "model": "claude-3-5-sonnet-20240620",
    "role": "assistant",
    "stop_reason": "end_turn",
    "stop_sequence": null,
    "type": "message",
    "usage": {
        "input_tokens": 2095,
        "output_tokens": 503
    }
}"#;

    /// A captured non-streaming response (Opus 4.8, 2026-06-12) round-trips
    /// exactly — guards `usage.output_tokens_details` (sent even with thinking
    /// off) and the full response envelope. Streaming twin:
    /// `system_after_server_tool.sse.stream.jsonl`, gated by wire coverage.
    #[test]
    fn captured_response_roundtrip() {
        let message: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/system_after_server_tool.response.json"
        ));
        assert_eq!(
            message
                .usage
                .output_tokens_details
                .expect("wire sends output_tokens_details")
                .thinking_tokens,
            0
        );
    }

    /// Live (Haiku 4.5, 2026-12-23): the object form of the request's
    /// `container` is answered with the skills it loaded, resolved to a
    /// version; the next request carries both on.
    #[test]
    fn captured_container_skills() {
        let message: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/fields/container_skills.response.json"
        ));
        let container = message.container.as_deref().unwrap();
        let xlsx = Skill::anthropic("xlsx").version("20261204");
        assert_eq!(container.skills, Some(vec![xlsx.clone()]));
        assert_eq!(
            prompt::Container::from(container),
            prompt::Container::new(container.id.clone()).add_skill(xlsx)
        );
    }

    /// The shape the reference documents (2026-12-23), not a capture:
    /// `type` survives, and one this crate doesn't know does too.
    #[test]
    fn stop_details_keep_their_type() {
        for (kind, expected) in [
            ("refusal", StopReason::Refusal),
            // Every stop of a resumable request has details.
            ("end_turn", StopReason::EndTurn),
            ("future_details", StopReason::Other("future_details".into())),
        ] {
            let details = crate::utils::roundtrip::<StopDetails>(&format!(
                r#"{{"type":"{kind}","category":"bio","explanation":"No."}}"#
            ));
            assert_eq!(details.kind, Some(expected));
        }
        // Saved before the crate kept the type.
        let old: StopDetails =
            serde_json::from_str(r#"{"category":"bio"}"#).unwrap();
        assert_eq!(old, StopDetails::default().category("bio"));
        assert_eq!(old.kind, None);
    }

    #[test]
    fn debug_hides_the_fallback_credit_token() {
        let details = StopDetails::default().fallback_credit("c2VjcmV0", true);
        let debug = format!("{details:?}");
        assert!(!debug.contains("c2VjcmV0"), "{debug}");
        assert!(debug.contains("<8 bytes>"), "{debug}");
    }

    /// Live (Opus 5.5, 2026-12-23): fast mode, reported in the usage.
    #[test]
    fn captured_speed() {
        let message: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/fields/speed_fast.response.json"
        ));
        assert_eq!(message.usage.speed, Some(Speed::Fast));
        let sum = message.usage + Usage::default();
        assert_eq!(sum.speed, Some(Speed::Fast));
    }

    /// Live (2026-12-23): every context-editing and compaction response
    /// round-trips exactly, and its stream assembles into the same shape.
    #[test]
    fn captured_context_responses() {
        use crate::{
            prompt::message::Block, stream::tests::assembled, utils::roundtrip,
        };

        macro_rules! twins {
            ($name:literal) => {
                [
                    roundtrip::<Message>(include_str!(concat!(
                        "../../test/data/context/",
                        $name,
                        ".response.json"
                    ))),
                    assembled(include_str!(concat!(
                        "../../test/data/context/",
                        $name,
                        ".sse.stream.jsonl"
                    ))),
                ]
            };
        }

        for message in twins!("clear_tools") {
            let context = message.context_management.unwrap();
            assert_eq!(
                context.applied_edits,
                [AppliedEdit::ClearToolUses {
                    cleared_tool_uses: 2,
                    cleared_input_tokens: 66,
                }]
            );
            assert!(message.usage.iterations.is_none());
        }

        for message in twins!("clear_thinking") {
            let context = message.context_management.unwrap();
            assert_eq!(
                context.applied_edits,
                [AppliedEdit::ClearThinking {
                    cleared_thinking_turns: 2,
                    cleared_input_tokens: 46,
                }]
            );
            assert_eq!(
                context.applied_edits[0].cleared_input_tokens(),
                Some(46)
            );
        }

        // On demand: a lone signed block, whole in its start event.
        for message in twins!("compact_on_demand") {
            assert_eq!(message.stop_reason, Some(StopReason::Compaction));
            let [
                Block::Compaction {
                    content: Some(_),
                    signature: Some(_),
                    ..
                },
            ] = message.inner.content.as_slice()
            else {
                panic!("{message:?}");
            };
            assert!(message.context_management.is_none());
            assert_eq!(message.usage.input_tokens, 0);
            assert_eq!(message.usage.billed().input_tokens, 120);
        }

        // At a threshold: an unsigned block, then the reply.
        for message in twins!("compact_threshold") {
            assert_eq!(message.stop_reason, Some(StopReason::EndTurn));
            assert!(message.inner.content.compaction_summary().is_some());
            let [
                Block::Compaction {
                    signature: None, ..
                },
                Block::Thought { .. },
                Block::Text { .. },
            ] = message.inner.content.as_slice()
            else {
                panic!("{message:?}");
            };
            let context = message.context_management.unwrap();
            assert!(context.applied_edits.is_empty());
            let steps = message.usage.iterations.clone().unwrap();
            assert_eq!(steps[0].kind, IterationKind::Compaction);
            assert_eq!(steps[1].kind, IterationKind::Message);
            assert_eq!(steps[1].input_tokens, message.usage.input_tokens);
            assert_eq!(
                message.usage.billed().input_tokens,
                steps[0].input_tokens + steps[1].input_tokens
            );
        }

        // Paused there. The stream starts by reporting the input before it
        // was compacted; the turn's own is none, as unstreamed.
        for message in twins!("compact_threshold_pause") {
            assert_eq!(message.disposition(), Disposition::Paused);
            assert_eq!(message.inner.content.len(), 1);
            assert_eq!(message.usage.input_tokens, 0);
            assert_eq!(message.usage.output_tokens, 0);
            assert_eq!(message.usage.billed().input_tokens, 79_703);
        }

        // `tool_changes` are kept for the block's next trip.
        let message: Message = roundtrip(include_str!(
            "../../test/data/context/compact_tool_changes.response.json"
        ));
        assert!(matches!(
            message.inner.content.as_slice(),
            [Block::Compaction { tool_changes: Some(changes), .. }]
                if changes.len() == 1
        ));

        // No summary: an empty turn with the summarization's stop reason.
        let message: Message = roundtrip(include_str!(
            "../../test/data/context/compact_clipped.response.json"
        ));
        assert_eq!(message.disposition(), Disposition::Clipped);
        assert!(message.inner.content.is_empty());
        assert_eq!(message.usage.billed().output_tokens, 10);

        // The reply to a conversation opening with the block.
        let _: Message = roundtrip(include_str!(
            "../../test/data/context/compact_replay.response.json"
        ));
    }

    /// The advisor tool's documented example (2026-12-23): its tokens are
    /// billed, at its own model's rate, and not in the top-level counts.
    #[test]
    fn an_advisor_is_billed() {
        let usage: Usage = crate::utils::roundtrip(
            r#"{"input_tokens":1760,"output_tokens":531,"iterations":[
                {"type":"message","input_tokens":412,"output_tokens":89},
                {"type":"advisor_message","model":"claude-opus-5-6",
                 "input_tokens":823,"output_tokens":1612},
                {"type":"message","input_tokens":1348,"output_tokens":442}]}"#,
        );
        assert_eq!(usage.billed(), TokenCounts::new(2583, 2143));
    }

    #[test]
    fn unmodeled_edits_and_iterations_round_trip() {
        use crate::utils::roundtrip;

        let context: ContextManagement = roundtrip(
            r#"{"applied_edits":[{"type":"new_20990101","cleared_input_tokens":7}]}"#,
        );
        assert!(matches!(context.applied_edits[0], AppliedEdit::Other(_)));
        assert_eq!(context.applied_edits[0].cleared_input_tokens(), Some(7));

        let a: Usage = roundtrip(
            r#"{"input_tokens":1,"output_tokens":2,"iterations":[
                {"type":"compaction","input_tokens":10,"output_tokens":20},
                {"type":"new_kind","model":"claude-haiku-5-5",
                 "input_tokens":1,"output_tokens":2}]}"#,
        );
        let steps = a.iterations.as_ref().unwrap();
        assert_eq!(steps[1].kind, IterationKind::Other("new_kind".into()));
        // Summed requests keep every compaction's bill, whichever had one.
        let sum = a.clone() + Usage::from(TokenCounts::new(100, 200)) + a;
        assert_eq!(sum.billed(), TokenCounts::new(122, 244));
        assert_eq!(sum.counts, TokenCounts::new(102, 204));
    }

    /// Live (Haiku 4.5, 2026-09-30): turns that stop with a client call in
    /// them, each round-tripping exactly. A stop sequence matched inside the
    /// call's input truncates it to valid, closed JSON; `max_tokens` leaves
    /// valid JSON missing a required argument. Neither dispatches: the gated
    /// accessors are empty, though the raw content still holds the call.
    #[test]
    fn captured_turns_cut_a_call_short() {
        let cases = [
            (
                include_str!(
                    "../../test/data/stop/stop_sequence_tool.response.json"
                ),
                StopReason::StopSequence,
                Disposition::Done,
            ),
            (
                include_str!(
                    "../../test/data/stop/stop_sequence_text_tool.response.json"
                ),
                StopReason::StopSequence,
                Disposition::Done,
            ),
            (
                include_str!("../../test/data/stop/clip_tool.response.json"),
                StopReason::MaxTokens,
                Disposition::Clipped,
            ),
        ];
        for (fixture, reason, disposition) in cases {
            let message: Message = crate::utils::roundtrip(fixture);
            assert_eq!(message.stop_reason.as_ref(), Some(&reason));
            assert_eq!(message.disposition(), disposition);
            assert!(message.tool_use().is_none());
            assert_eq!(message.tool_uses().count(), 0);
            let raw: Vec<_> = message.inner.content.tool_uses().collect();
            assert_eq!(raw.len(), 1, "{reason:?}: the call is still there");
            assert_eq!(raw[0].name, "write_file");
            assert_eq!(raw[0].input["path"], "hello.py");
            match reason {
                StopReason::StopSequence => {
                    assert_eq!(
                        message.stop_sequence.as_deref(),
                        Some("print(")
                    );
                    assert!(raw[0].input["contents"].is_string());
                }
                // Valid JSON, missing the required `contents`.
                _ => assert!(raw[0].input.get("contents").is_none()),
            }
        }
    }

    /// Live (Haiku 4.5, 2026-09-30): a forced call clipped 140 tokens deep
    /// into its `contents` string. The input keeps only the completed
    /// member — the one being generated is dropped whole, not cut off — so
    /// it is valid JSON missing an argument, and never dispatchable.
    #[test]
    fn captured_clip_keeps_completed_members() {
        let message: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/stop/clip_long_tool.response.json"
        ));
        assert_eq!(message.stop_reason, Some(StopReason::MaxTokens));
        assert_eq!(message.usage.output_tokens, 140);
        assert_eq!(message.disposition(), Disposition::Clipped);
        assert!(message.tool_use().is_none());
        assert_eq!(message.tool_uses().count(), 0);

        let [call] = &message.inner.content.tool_uses().collect::<Vec<_>>()[..]
        else {
            panic!("one raw call: {:?}", message.inner.content);
        };
        assert_eq!(call.name, "write_file");
        let members: Vec<_> =
            call.input.as_object().expect("an object").iter().collect();
        let path = serde_json::Value::from("story.txt");
        assert_eq!(members, [(&"path".to_string(), &path)]);
    }

    /// Live (Haiku 5.5, 2026-12-23): `max_tokens: 0` answers with the reason
    /// of a clipped turn, and nothing was clipped.
    #[test]
    fn captured_prewarm_is_not_clipped() {
        let message: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/prewarm/written.response.json"
        ));
        assert_eq!(message.stop_reason, Some(StopReason::MaxTokens));
        assert_eq!(message.usage.cache_creation_input_tokens, Some(8403));
        assert!(message.is_prewarm());
        assert_eq!(message.disposition(), Disposition::Done);
        assert_eq!(message.thread(), None);
        assert!(matches!(
            message.json::<serde_json::Value>(),
            Err(JsonError::NoTextBlock)
        ));

        // With resumption on: there is nothing to go on with either.
        let resumable: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/prewarm/resumable.response.json"
        ));
        assert!(resumable.is_prewarm());
        assert_eq!(resumable.resumption_token(), None);

        // A turn clipped before its first block closed did generate.
        let mut clipped = message;
        clipped.usage.output_tokens = 20;
        assert!(!clipped.is_prewarm());
        assert_eq!(clipped.disposition(), Disposition::Clipped);
    }

    #[test]
    #[allow(deprecated)]
    fn deserialize_response_message() {
        let message: Message = serde_json::from_str(RESPONSE_JSON).unwrap();
        assert_eq!(message.inner.content.len(), 1); // single block
        assert_eq!(message.id, "msg_013Zva2CMHLNnXjNJJKqJ2EF");
        assert_eq!(message.model, crate::Id::Sonnet35_20240620);
        assert!(matches!(message.stop_reason, Some(StopReason::EndTurn)));
        assert_eq!(message.stop_sequence, None);
    }

    #[test]
    fn test_apply_delta() {
        let mut message: Message = serde_json::from_str(RESPONSE_JSON).unwrap();
        let delta = MessageDelta::default()
            .stop_reason(StopReason::MaxTokens)
            .stop_sequence("sequence");

        message.apply_delta(delta);

        assert_eq!(message.stop_reason, Some(StopReason::MaxTokens));
        assert_eq!(message.stop_sequence, Some("sequence".into()));
    }

    #[test]
    fn test_tool_use() {
        let mut message: Message = serde_json::from_str(RESPONSE_JSON).unwrap();
        assert!(message.tool_use().is_none());

        message.stop_reason = Some(StopReason::ToolUse);
        assert!(message.tool_use().is_none());

        message.inner.content.push(
            crate::tool::Use::new("name", serde_json::json!({})).with_id("id"),
        );
        assert!(message.tool_use().is_some());
    }

    /// What a model called before it declined is not for anyone to run,
    /// whichever way the calls are read.
    #[test]
    fn tool_uses_leaves_out_a_declined_models_calls() {
        let read = |last: &str| -> Message {
            serde_json::from_str(&format!(
                r#"{{"id":"msg_1","type":"message","role":"assistant",
                "model":"claude-opus-4-8","stop_reason":"tool_use",
                "stop_sequence":null,
                "usage":{{"input_tokens":1,"output_tokens":1}},"content":[
                {{"type":"tool_use","id":"declined","name":"rm","input":{{}}}},
                {{"type":"fallback","from":{{"model":"claude-fable-5"}},
                  "to":{{"model":"claude-opus-4-8"}},
                  "trigger":{{"type":"refusal","category":"cyber"}}}}{last}]}}"#
            ))
            .unwrap()
        };
        let ids = |message: &Message| -> [Vec<String>; 2] {
            let id = |call: &crate::tool::Use| call.id.to_string();
            [
                message.tool_uses().map(id).collect(),
                message.inner.content.tool_uses().map(id).collect(),
            ]
        };
        let none: [Vec<String>; 2] = Default::default();

        let message = read("");
        assert_eq!(ids(&message), none);
        assert!(message.tool_use().is_none());

        let message =
            read(r#",{"type":"tool_use","id":"kept","name":"ls","input":{}}"#);
        assert_eq!(ids(&message), [vec!["kept"], vec!["kept"]]);
        assert_eq!(message.tool_use().unwrap().id, "kept");
    }

    /// Parallel calls all surface, but only under `stop_reason: tool_use` —
    /// a refused or truncated turn's calls never reach dispatch.
    #[test]
    fn tool_uses_gated_on_stop_reason() {
        let mut message: Message = serde_json::from_str(RESPONSE_JSON).unwrap();
        let call = |id| {
            crate::tool::Use::new("n", serde_json::Value::Null).with_id(id)
        };
        message.inner.content.push(call("a"));
        message.inner.content.push("between");
        message.inner.content.push(call("b"));

        let ids = |m: &Message| -> Vec<String> {
            m.tool_uses().map(|call| call.id.to_string()).collect()
        };
        for reason in [
            StopReason::EndTurn,
            StopReason::MaxTokens,
            StopReason::StopSequence,
            StopReason::PauseTurn,
            StopReason::Refusal,
            StopReason::ModelContextWindowExceeded,
            StopReason::SchemaEnforcementFailed,
            StopReason::Compaction,
            StopReason::ServerTimeout,
            StopReason::Other("new".into()),
        ] {
            message.stop_reason = Some(reason.clone());
            assert!(ids(&message).is_empty(), "{reason:?} dispatched");
        }
        message.stop_reason = None;
        assert!(ids(&message).is_empty());

        message.stop_reason = Some(StopReason::ToolUse);
        assert_eq!(ids(&message), ["a", "b"]);
    }

    /// Text that parses proves nothing: `[1, 2` cut after `[1]` would.
    #[test]
    fn json_refuses_a_reply_that_is_not_finished() {
        use strum::IntoEnumIterator;

        let json = RESPONSE_JSON.replace("Hi! My name is Claude.", "[1]");
        let mut message: Message = serde_json::from_str(&json).unwrap();
        for reason in StopReason::iter().map(Some).chain([None]) {
            message.stop_reason = reason.clone();
            let parsed = message.json::<Vec<u8>>();
            match message.stop_reason.as_ref().map(|_| message.disposition()) {
                None | Some(Disposition::Done)
                    if reason != Some(StopReason::Refusal) =>
                {
                    assert_eq!(parsed.unwrap(), [1], "{reason:?}");
                }
                Some(Disposition::Clipped | Disposition::Paused) => {
                    let Err(JsonError::Unfinished(why)) = parsed else {
                        panic!("{reason:?}: {parsed:?}");
                    };
                    assert_eq!(Some(why), reason);
                }
                _ => assert!(parsed.is_err(), "{reason:?}"),
            }
        }
    }

    /// The two stop reasons added to the docs after the first six, by their
    /// wire names (platform.claude.com, "Handling stop reasons", read
    /// 2026-12-22). A `schema_enforcement_failed` turn is an error to
    /// [`Message::json`] and dispatches nothing, even carrying a call.
    #[test]
    fn later_stop_reasons_parse_and_never_dispatch() {
        let with_reason = |reason: &str| -> Message {
            let mut json: serde_json::Value =
                serde_json::from_str(RESPONSE_JSON).unwrap();
            json["stop_reason"] = reason.into();
            let mut message: Message = serde_json::from_value(json).unwrap();
            message.inner.content.push(
                crate::tool::Use::new("name", serde_json::json!({}))
                    .with_id("id"),
            );
            message
        };

        let clipped = with_reason("model_context_window_exceeded");
        assert_eq!(
            clipped.stop_reason,
            Some(StopReason::ModelContextWindowExceeded)
        );
        assert_eq!(clipped.disposition(), Disposition::Clipped);
        assert_eq!(clipped.tool_uses().count(), 0);

        let failed = with_reason("schema_enforcement_failed");
        assert_eq!(
            failed.stop_reason,
            Some(StopReason::SchemaEnforcementFailed)
        );
        assert_eq!(failed.disposition(), Disposition::Discard);
        assert_eq!(failed.tool_uses().count(), 0);
        assert!(failed.tool_use().is_none());
        assert!(matches!(
            failed.json::<serde_json::Value>(),
            Err(JsonError::SchemaEnforcementFailed)
        ));
        assert_eq!(
            serde_json::to_value(failed.stop_reason).unwrap(),
            "schema_enforcement_failed"
        );
    }

    /// A stop reason this crate doesn't know no longer fails the response:
    /// it round-trips, dispatches nothing and is never a clean finish.
    #[test]
    fn an_unknown_stop_reason_round_trips_and_never_finishes() {
        let json = RESPONSE_JSON.replace("end_turn", "a_new_reason");
        let mut message: Message = crate::utils::roundtrip(&json);
        let reason = StopReason::Other("a_new_reason".into());
        assert_eq!(message.stop_reason, Some(reason));
        assert_eq!(message.disposition(), Disposition::Other);
        assert!(matches!(
            message.json::<serde_json::Value>(),
            Err(JsonError::UnknownStopReason(reason))
                if reason == "a_new_reason"
        ));
        message.inner.content.push(
            crate::tool::Use::new("name", serde_json::json!({})).with_id("id"),
        );
        assert_eq!(message.tool_uses().count(), 0);
        assert_eq!(message.disposition(), Disposition::Other);
    }

    #[test]
    fn test_disposition() {
        use strum::IntoEnumIterator;

        let mut message: Message = serde_json::from_str(RESPONSE_JSON).unwrap();
        let classify = |message: &Message, reason| {
            let mut message = message.clone();
            message.stop_reason = reason;
            message.disposition()
        };

        // The `match` (no `_` arm) is the compile-time guard: a new
        // `StopReason` won't build until it's classified here. `EnumIter`
        // visits every variant, so none escapes the assertion.
        for reason in StopReason::iter() {
            let expected = match reason {
                StopReason::PauseTurn | StopReason::Compaction => {
                    Disposition::Paused
                }
                StopReason::MaxTokens
                | StopReason::ServerTimeout
                | StopReason::ModelContextWindowExceeded => {
                    Disposition::Clipped
                }
                StopReason::SchemaEnforcementFailed => Disposition::Discard,
                StopReason::ToolUse => Disposition::ToolUse,
                StopReason::Other(_) => Disposition::Other,
                StopReason::EndTurn
                | StopReason::StopSequence
                | StopReason::Refusal => Disposition::Done,
            };
            assert_eq!(classify(&message, Some(reason)), expected);
        }

        // A compaction goes on from an unsigned summary only: signed, it is
        // the answer; without a summary, resending would compact again.
        for (content, signature, expected) in [
            (Some("So far."), None, Disposition::Paused),
            (Some("So far."), Some("c2ln"), Disposition::Compaction),
            (None, None, Disposition::Compaction),
        ] {
            let mut message = message.clone();
            message.inner.content = vec![prompt::message::Block::Compaction {
                content: content.map(Into::into),
                encrypted_content: None,
                signature: signature.map(Into::into),
                tool_changes: None,
                cache_control: None,
            }]
            .into();
            let reason = Some(StopReason::Compaction);
            assert_eq!(classify(&message, reason), expected);
            let refused = classify(&message, Some(StopReason::Refusal));
            assert_eq!(
                refused == Disposition::Compaction,
                expected == Disposition::Compaction
            );
        }

        // No stop reason: inferred from the content.
        assert_eq!(classify(&message, None), Disposition::Done);
        message.inner.content.push(
            crate::tool::Use::new("name", serde_json::json!({})).with_id("id"),
        );
        assert_eq!(classify(&message, None), Disposition::ToolUse);

        // A clipped turn stays clipped, tool call or not.
        assert_eq!(
            classify(&message, Some(StopReason::MaxTokens)),
            Disposition::Clipped
        );
    }

    #[test]
    #[allow(deprecated)]
    fn test_deserialize_response_message() {
        let static_message: Message =
            serde_json::from_str(RESPONSE_JSON).unwrap();

        assert_eq!(static_message.id, "msg_013Zva2CMHLNnXjNJJKqJ2EF");
        assert_eq!(static_message.model, crate::Id::Sonnet35_20240620);
        assert!(matches!(
            static_message.stop_reason,
            Some(StopReason::EndTurn)
        ));
        assert_eq!(static_message.stop_sequence, None);
        assert_eq!(static_message.usage.input_tokens, 2095);
        assert_eq!(static_message.usage.output_tokens, 503);
    }

    #[test]
    fn stop_reason_refusal_deserializes() {
        let sr: StopReason = serde_json::from_str("\"refusal\"").unwrap();
        assert!(matches!(sr, StopReason::Refusal));
        // And roundtrips.
        assert_eq!(serde_json::to_string(&sr).unwrap(), "\"refusal\"");
    }

    #[derive(serde::Deserialize, PartialEq, Debug)]
    struct VoteIntent {
        post_id: String,
        support: bool,
    }

    fn message_with(
        stop_reason: Option<StopReason>,
        content: prompt::message::Content,
    ) -> Message {
        Message {
            id: "id".into(),
            kind: None,
            inner: prompt::AssistantMessage::new(
                prompt::message::markers::Assistant,
                content,
            ),
            model: crate::Id::Haiku45.into(),
            stop_reason,
            stop_sequence: None,
            stop_details: None,
            usage: Usage::default(),
            container: None,
            diagnostics: None,
            incomplete_content: None,
            context_management: None,
            input_transformations: None,
            meta: Default::default(),
            unknown_deltas: vec![],
        }
    }

    #[test]
    fn json_parses_single_part_text() {
        let message = message_with(
            Some(StopReason::EndTurn),
            prompt::message::Content::text(
                r#"{"post_id":"abc","support":true}"#,
            ),
        );
        let parsed: VoteIntent = message.json().unwrap();
        assert_eq!(
            parsed,
            VoteIntent {
                post_id: "abc".into(),
                support: true
            }
        );
    }

    #[test]
    fn json_skips_leading_thought_blocks() {
        use prompt::message::{Block, Content};
        let content = Content(vec![
            Block::Thought {
                thought: "Let me think about this...".into(),
                signature: "sig".into(),
            },
            Block::Text {
                text: r#"{"post_id":"abc","support":false}"#.into(),
                citations: None,
                cache_control: None,
            },
        ]);
        let message = message_with(Some(StopReason::EndTurn), content);
        let parsed: VoteIntent = message.json().unwrap();
        assert_eq!(
            parsed,
            VoteIntent {
                post_id: "abc".into(),
                support: false
            }
        );
    }

    #[test]
    fn json_returns_refusal_on_refusal_stop() {
        let message = message_with(
            Some(StopReason::Refusal),
            prompt::message::Content::text("I can't help with that."),
        );
        let err = message.json::<VoteIntent>().unwrap_err();
        assert!(matches!(err, JsonError::Refusal));
    }

    #[test]
    fn json_returns_tool_use_on_tool_stop() {
        let message = message_with(
            Some(StopReason::ToolUse),
            prompt::message::Content::text(""),
        );
        let err = message.json::<VoteIntent>().unwrap_err();
        assert!(matches!(err, JsonError::ToolUse));
    }

    #[test]
    fn json_returns_no_text_block_when_only_tool_blocks() {
        use prompt::message::{Block, Content};
        let content = Content(vec![Block::ToolUse {
            call: crate::tool::Use::new("x", serde_json::json!({}))
                .with_id("u"),
        }]);
        // stop_reason == EndTurn so we pass the stop-reason guard and hit
        // the no-text-block path.
        let message = message_with(Some(StopReason::EndTurn), content);
        let err = message.json::<VoteIntent>().unwrap_err();
        assert!(matches!(err, JsonError::NoTextBlock));
    }

    #[test]
    fn json_errors_do_not_show_the_text() {
        // Made up.
        const KEY: &str = "sk-ant-api03-Zq7Xw2Vb9Nm4Kj6Hg8Fd3Sa5Po1Iu0Yt";
        let inner: prompt::AssistantMessage =
            serde_json::from_value(serde_json::json!({
                "role": "assistant",
                "content": [{"type": "text", "text": format!("\"{KEY}\"")}],
            }))
            .unwrap();
        let mut message = Message::builder("m", inner).build();
        let error = message.json::<u8>().unwrap_err();
        assert_eq!(
            error.to_string(),
            "failed to deserialize structured output: invalid type: string \
             \"[45 bytes]\", expected u8 at line 1 column 47"
        );
        message.stop_reason = Some(StopReason::Other(KEY.into()));
        for error in [error, message.json::<u8>().unwrap_err()] {
            let source = std::error::Error::source(&error)
                .map(|source| format!("{source} {source:?}"));
            let shown = format!("{error} {error:?} {source:?}");
            assert!(!shown.contains("Zq7Xw2Vb"), "{shown}");
        }
        let error = message.deny_unknown().unwrap_err();
        assert_eq!(error.to_string(), "unknown stop reason `[45 bytes]`");
    }

    #[test]
    fn json_propagates_serde_errors() {
        let message = message_with(
            Some(StopReason::EndTurn),
            prompt::message::Content::text("not json"),
        );
        let err = message.json::<VoteIntent>().unwrap_err();
        assert!(matches!(err, JsonError::Json(_)));
    }

    #[test]
    fn usage_roundtrips_without_cache_fields() {
        // The wire omits the cache-token fields when no caching is involved
        // (e.g. a plain `message_start` usage). Re-serializing must not invent
        // explicit `null`s for them. See issue #93.
        let usage: Usage = crate::utils::roundtrip(
            r#"{"input_tokens":472,"output_tokens":2}"#,
        );
        assert_eq!(usage.cache_creation_input_tokens, None);
        assert_eq!(usage.cache_read_input_tokens, None);
    }

    #[test]
    #[cfg(feature = "markdown")]
    fn test_markdown() {
        use crate::markdown::ToMarkdown;

        let message = Message {
            id: "id".into(),
            kind: None,
            inner: prompt::AssistantMessage::new(
                prompt::message::markers::Assistant,
                prompt::message::Content::text("Hello, **world**!"),
            ),
            model: crate::Id::Haiku45.into(),
            stop_reason: None,
            stop_sequence: None,
            stop_details: None,
            usage: TokenCounts {
                input_tokens: 1,
                cache_creation_input_tokens: Some(2),
                cache_read_input_tokens: Some(3),
                output_tokens: 4,
                ..Default::default()
            }
            .into(),
            container: None,
            diagnostics: None,
            incomplete_content: None,
            context_management: None,
            input_transformations: None,
            meta: Default::default(),
            unknown_deltas: vec![],
        };

        let expected = "### Assistant\n\nHello, **world**!";
        let markdown = message.markdown().unwrap();
        assert_eq!(markdown.as_ref(), expected);
    }

    /// The builder reproduces a wire-deserialized message exactly — the
    /// provider-side construction path (#134) is field-for-field equivalent
    /// to the deserialize path the `Client` uses.
    #[test]
    #[allow(deprecated)]
    fn builder_matches_deserialize_path() {
        let wire: Message = serde_json::from_str(RESPONSE_JSON).unwrap();

        let built =
            Message::builder(crate::Id::Sonnet35_20240620, wire.inner.clone())
                .id("msg_013Zva2CMHLNnXjNJJKqJ2EF")
                .stop_reason(StopReason::EndTurn)
                .usage(TokenCounts::new(2095, 503))
                .build();

        assert_eq!(built, wire);
    }

    /// Builder defaults: fresh non-empty UUID id, `Kind::Message`, custom
    /// model id, default usage — and the result serde round-trips.
    #[test]
    fn builder_defaults_round_trip() {
        let wire: Message = serde_json::from_str(RESPONSE_JSON).unwrap();

        let built = Message::builder("local-model", wire.inner).build();

        assert!(!built.id.is_empty());
        assert!(matches!(built.kind, Some(Kind::Message)));
        assert_eq!(built.model.name(), "local-model");
        assert!(built.stop_reason.is_none());

        let json = serde_json::to_string(&built).unwrap();
        let round: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(round, built);
    }

    /// Live (2026-12-23; only the token is replaced): every resumable
    /// response, whole. A stop always has details, and only a paused one a
    /// token.
    #[test]
    fn captured_resumable_responses() {
        let paused: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/resumption/pause_turn.response.json"
        ));
        assert_eq!(paused.resumption_token(), Some(&"TOKEN".into()));
        assert_eq!(paused.disposition(), Disposition::Paused);

        let resumed: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/resumption/resumed.response.json"
        ));
        assert_eq!(resumed.resumption_token(), None);
        let details = resumed.stop_details.as_ref().unwrap();
        assert_eq!(details.kind, Some(StopReason::EndTurn));
        assert!(details.resumption.is_none());

        let text: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/resumption/clip_text.response.json"
        ));
        assert!(matches!(
            text.incomplete_content.as_deref(),
            Some([IncompleteBlock::Text { .. }])
        ));
        assert_eq!(text.disposition(), Disposition::Clipped);

        let tool: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/resumption/clip_tool.response.json"
        ));
        assert!(matches!(
            tool.incomplete_content.as_deref(),
            Some([IncompleteBlock::ToolUse { .. }])
        ));
    }

    /// Live (2026-12-23): fallbacks set and not used.
    #[test]
    fn captured_unused_fallback() {
        let message: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/fallback/unused.response.json"
        ));
        assert!(!message.used_fallback());
        let [step] = message.usage.iterations.as_deref().unwrap() else {
            panic!("{:?}", message.usage);
        };
        assert_eq!(step.kind, IterationKind::Message);
        assert_eq!(step.model, None);
        assert_eq!(step.input_tokens, message.usage.input_tokens);

        let sum = message.usage.clone() + message.usage;
        assert_eq!(sum.iterations.unwrap().len(), 2);
    }

    /// The docs' example of an answered fallback: not a capture.
    #[test]
    fn documented_fallback() {
        let message: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/fallback/answered.docs.json"
        ));
        assert!(message.used_fallback());
        assert_eq!(message.model, crate::Id::Opus48);
        let prompt::message::Block::Fallback { from, to, trigger } =
            &message.inner.content[0]
        else {
            panic!("{:?}", message.inner.content);
        };
        assert_eq!(from.model, crate::Id::Fable5);
        assert_eq!(to.model, crate::Id::Opus48);
        assert_eq!(
            trigger,
            &prompt::FallbackTrigger::Refusal {
                category: Some(RefusalCategory::Cyber)
            }
        );

        // The answer's tokens, and those of the model that declined.
        let usage = &message.usage;
        assert_eq!((usage.input_tokens, usage.output_tokens), (412, 264));
        let billed = usage.billed();
        assert_eq!((billed.input_tokens, billed.output_tokens), (947, 264));
        // Added to a request that kept to one model, nothing counts twice.
        let plain = Usage {
            iterations: Some(vec![Iteration::new(
                IterationKind::Message,
                TokenCounts::new(100, 10),
            )]),
            ..TokenCounts::new(100, 10).into()
        };
        let billed = (plain + usage.clone()).billed();
        assert_eq!((billed.input_tokens, billed.output_tokens), (1047, 274));

        // Every model declined: a fallback ran, and none answered.
        let mut refused = message;
        refused.stop_reason = Some(StopReason::Refusal);
        assert!(!refused.used_fallback());
    }

    /// A refusal's details, by the docs: not a capture.
    #[test]
    fn refusal_details() {
        let details: StopDetails = crate::utils::roundtrip(
            r#"{"type":"refusal","category":"cyber","explanation":"No.",
                "recommended_model":"claude-opus-5",
                "fallback_credit_token":"t","fallback_has_prefill_claim":true,
                "resumption":{"type":"available_on_other_model","token":"r"}}"#,
        );
        assert_eq!(details.category, Some(RefusalCategory::Cyber));
        // Not a token for the same model.
        let mut message: Message = serde_json::from_str(RESPONSE_JSON).unwrap();
        message.stop_details = Some(details.into());
        assert_eq!(message.resumption_token(), None);

        // Values the docs say may come.
        let details: StopDetails = crate::utils::roundtrip(
            r#"{"type":"refusal","category":"new_harm",
                "resumption":{"type":"later","after":5}}"#,
        );
        assert_eq!(details.category.unwrap().name(), "new_harm");
        assert!(matches!(
            details.resumption,
            Some(ResumptionStatus::Other(_))
        ));
        crate::utils::roundtrip::<IncompleteBlock>(
            r#"{"type":"incomplete_connector_text","connector_text":"x"}"#,
        );
    }

    #[test]
    fn refusal_category_names() {
        for name in [
            "cyber",
            "bio",
            "frontier_llm",
            "reasoning_extraction",
            "general_harms",
            "cryptanalysis",
        ] {
            let category = RefusalCategory::from(name);
            assert!(!matches!(category, RefusalCategory::Other(_)), "{name}");
            assert_eq!(serde_json::to_value(&category).unwrap(), name);
        }
    }

    /// "Read the JSON from the last `text` block": with server tools there can
    /// be text before it, and after a fallback the declined model's.
    #[test]
    fn json_reads_the_last_text_block() {
        let fallback = r#"{"type":"fallback",
            "from":{"model":"claude-fable-5"},
            "to":{"model":"claude-opus-4-8"},
            "trigger":{"type":"refusal","category":"cyber"}}"#;
        let read = |content: &[&str]| -> Result<Vec<u8>, JsonError> {
            let mut message: Message =
                serde_json::from_str(RESPONSE_JSON).unwrap();
            message.stop_reason = Some(StopReason::EndTurn);
            message.inner.content =
                serde_json::from_str(&format!("[{}]", content.join(",")))
                    .unwrap();
            message.json()
        };
        let answer = r#"{"type":"text","text":"[1,2,3]"}"#;

        let said = r#"{"type":"text","text":"I'll search first."}"#;
        assert_eq!(read(&[said, answer]).unwrap(), [1, 2, 3]);
        let earlier = r#"{"type":"text","text":"[9]"}"#;
        assert_eq!(read(&[earlier, answer]).unwrap(), [1, 2, 3]);
        let cut = r#"{"type":"text","text":"[1,2,"}"#;
        assert_eq!(read(&[cut, fallback, answer]).unwrap(), [1, 2, 3]);

        // What the declined model wrote is never the answer.
        assert!(matches!(
            read(&[earlier, fallback]),
            Err(JsonError::NoTextBlock)
        ));
    }

    /// The delta's totals can be of another attempt than the start's, whose
    /// breakdown by TTL then says nothing about them.
    #[test]
    fn a_delta_with_a_new_cache_total_replaces_its_breakdown() {
        let written = |tokens| {
            TokenCounts::default()
                .cache_creation_input_tokens(tokens)
                .cache_creation(
                    CacheCreation::default().ephemeral_5m_input_tokens(tokens),
                )
        };
        let steps: Vec<Iteration> = serde_json::from_str(
            r#"[{"type":"message","model":"claude-fable-5",
                 "input_tokens":5,"output_tokens":2,
                 "cache_creation_input_tokens":8000,
                 "cache_creation":{"ephemeral_5m_input_tokens":8000,
                                   "ephemeral_1h_input_tokens":0}},
                {"type":"fallback_message","model":"claude-opus-4-8",
                 "input_tokens":7,"output_tokens":3,
                 "cache_creation_input_tokens":500,
                 "cache_creation":{"ephemeral_5m_input_tokens":500,
                                   "ephemeral_1h_input_tokens":0}}]"#,
        )
        .unwrap();
        let delta = |tokens| {
            Usage::from(
                TokenCounts::new(7, 3).cache_creation_input_tokens(tokens),
            )
        };
        let five = |usage: TokenCounts| {
            usage.cache_creation.map(|c| c.ephemeral_5m_input_tokens)
        };

        let mut usage = Usage::from(written(8000));
        usage.apply_delta(delta(500).iterations(steps));
        assert_eq!(five(usage.counts), Some(500));
        assert_eq!(usage.billed().cache_creation_input_tokens, Some(8500));
        assert_eq!(five(usage.billed()), Some(8500));

        // Nothing to go by: none is better than a wrong one.
        let mut usage = Usage::from(written(8000));
        usage.apply_delta(delta(500));
        assert_eq!(five(usage.counts), None);

        // The same total, or none: still the start's.
        let mut usage = Usage::from(written(8000));
        usage.apply_delta(delta(8000));
        usage.apply_delta(TokenCounts::new(0, 9).into());
        assert_eq!(five(usage.counts), Some(8000));
    }
}
