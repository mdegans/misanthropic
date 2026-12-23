use std::borrow::Cow;

use super::{CacheMissReason, Diagnostics};
use crate::{
    model,
    prompt::{self, Skill, Speed},
    stream::MessageDelta,
};
use serde::{Deserialize, Serialize};

/// Errors returned by [`Message::json`].
///
/// Distinguishes between the four non-happy outcomes of parsing
/// structured output: the model refused, the model called a tool instead
/// of emitting text, the message had no text block to parse, or the text
/// block failed to deserialize.
#[derive(Debug, thiserror::Error)]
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
    #[error("the model stopped for an unknown reason: {0}")]
    UnknownStopReason(Cow<'static, str>),
}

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
    /// [`Refusal`](StopReason::Refusal), explicitly `null` otherwise. See
    /// [`StopDetails`].
    ///
    /// Boxed because it is absent on the vast majority of turns (only
    /// refusals populate it), keeping [`Message`] small.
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
    /// When the container expires (RFC 3339). Idle containers are reaped after
    /// ~4.5 minutes; respond before then to keep a paused turn alive.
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
    /// Apply a [`MessageDelta`] with metadata to the message.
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
    /// [`tool::Use`]: crate::tool::Use
    /// [`StopSequence`]: StopReason::StopSequence
    /// [`MaxTokens`]: StopReason::MaxTokens
    pub fn tool_uses(&self) -> impl Iterator<Item = &crate::tool::Use> {
        let dispatchable =
            matches!(self.stop_reason, Some(StopReason::ToolUse));
        self.inner
            .content
            .iter()
            .filter(move |_| dispatchable)
            .filter_map(prompt::message::Block::tool_use)
    }

    /// Why the prompt cache could not reuse the previous request's prefix, if
    /// [`diagnostics`](Self#structfield.diagnostics) says.
    pub fn cache_miss_reason(&self) -> Option<&CacheMissReason> {
        self.diagnostics.as_ref()?.cache_miss_reason.as_ref()
    }

    /// What a driver must do next with this turn — see [`Disposition`].
    pub fn disposition(&self) -> Disposition {
        match &self.stop_reason {
            Some(StopReason::PauseTurn) => Disposition::Paused,
            Some(
                StopReason::MaxTokens | StopReason::ModelContextWindowExceeded,
            ) => Disposition::Clipped,
            Some(StopReason::SchemaEnforcementFailed) => Disposition::Discard,
            Some(StopReason::ToolUse) => Disposition::ToolUse,
            Some(StopReason::Other(_)) => Disposition::Unknown,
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

    /// Parse the first [`Text`] [`Block`] as JSON into `T`, skipping any
    /// leading [`Thought`] / [`RedactedThought`] blocks produced by
    /// [Extended Thinking]. Intended for use with
    /// [`Prompt::output_config`]: when structured output is enabled, the
    /// response is guaranteed to contain exactly one JSON text block
    /// matching the supplied schema.
    ///
    /// Returns [`JsonError::Refusal`] / [`JsonError::ToolUse`] /
    /// [`JsonError::NoTextBlock`] for non-text outcomes so callers can
    /// handle [`Refusal`] explicitly without inspecting [`stop_reason`].
    ///
    /// [`Text`]: crate::prompt::message::Block::Text
    /// [`Thought`]: crate::prompt::message::Block::Thought
    /// [`RedactedThought`]: crate::prompt::message::Block::RedactedThought
    /// [`Block`]: crate::prompt::message::Block
    /// [`Prompt::output_config`]: crate::Prompt::output_config
    /// [`Refusal`]: StopReason::Refusal
    /// [`stop_reason`]: Message::stop_reason
    /// [Extended Thinking]: <https://docs.anthropic.com/en/docs/build-with-claude/extended-thinking>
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
            _ => {}
        }

        let text: &str = self
            .inner
            .content
            .iter()
            .find_map(|b| match b {
                Block::Text { text, .. } => Some(text.as_ref()),
                _ => None,
            })
            .ok_or(JsonError::NoTextBlock)?;

        Ok(serde_json::from_str(text)?)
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

    /// Finish. Infallible — every field has a sane provider-side default.
    pub fn build(self) -> Message {
        self.message
    }
}

/// Reason the model stopped generating tokens. A reason this crate doesn't
/// know is an [`Other`](Self::Other) and round-trips.
#[derive(Clone, Debug, Serialize, Deserialize, derive_more::IsVariant)]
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
    /// A reason this crate doesn't know, by its wire name — e.g. one
    /// Anthropic adds after this release. Never treated as a clean finish:
    /// see [`Disposition::Unknown`].
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// What a driver must do next with a response [`Message`] — the pause / clip /
/// dispatch lore in one place, classified by [`Message::disposition`] from its
/// [`StopReason`] ([`stop_reason`](Message::stop_reason) stays available for
/// finer policy). Pure classification: *how* to handle a clip or a pause is
/// driver policy.
///
/// Deliberately exhaustive (no `#[non_exhaustive]`): a new disposition should
/// break every driver's `match` at compile time, not slip past a `_` arm.
///
/// # Example
///
/// A minimal agent loop — `Prompt::user` to start, [`Prompt::seat`] to append:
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
/// let mut pending: Option<SystemMessage> = None;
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
///         Disposition::Unknown => break,
///         // tool_use, or pause_turn (a server tool still running; resending
///         // resumes it): seat the turn, then answer its client calls, if
///         // any, in one user turn (results must lead it). The content's
///         // calls, raw: `response.tool_uses()` is gated on `tool_use`, so
///         // misses a paused turn's and a turn inferred without a reason.
///         Disposition::Paused | Disposition::ToolUse => {
///             let content = &response.inner.content;
///             let calls: Vec<_> = content.tool_uses().cloned().collect();
///             prompt.seat(response, &mut pending)?;
///             if calls.is_empty() {
///                 continue;
///             }
///             let mut results = Vec::with_capacity(calls.len());
///             for call in calls {
///                 results.push(Block::from(toolbox.call(call).await));
///             }
///             prompt.seat((Role::User, results), &mut pending)?;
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
///                 prompt.seat(response, &mut pending)?;
///             }
///             break;
///         }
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
/// [`Prompt::seat`]: crate::Prompt::seat
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, derive_more::IsVariant)]
pub enum Disposition {
    /// [`PauseTurn`](StopReason::PauseTurn): a server tool is still running.
    /// Seat the turn (answering any client calls it makes — [programmatic
    /// tool calling]) and resend to resume it; abandoning it means dropping
    /// the whole paused turn.
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    Paused,
    /// [`MaxTokens`](StopReason::MaxTokens) or
    /// [`ModelContextWindowExceeded`](StopReason::ModelContextWindowExceeded):
    /// the turn is incomplete. A call it clips keeps only its completed
    /// arguments — the one in progress is dropped whole, leaving valid JSON
    /// missing arguments — and, streamed, its block never closes. Never seat
    /// the turn or dispatch its calls. Which limit clipped it is in the
    /// [`stop_reason`](Message::stop_reason): a higher `max_tokens` cures
    /// the first, only a shorter input the second.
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
    Unknown,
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
    /// Nor an empty one: the API rejects an empty turn.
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
/// [`Refusal`](StopReason::Refusal). See [refusals].
///
/// [refusals]: <https://platform.claude.com/docs/en/test-and-evaluate/strengthen-guardrails/handle-streaming-refusals>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StopDetails {
    /// What the details are of. Always a refusal today, and the default.
    #[serde(rename = "type", default)]
    pub kind: StopDetailsKind,
    /// Refusal category, e.g. `"cyber"` or `"bio"`; `null` when the API
    /// doesn't classify the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<Cow<'static, str>>,
    /// Human-readable explanation of the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<Cow<'static, str>>,
}

/// What a [`StopDetails`] describes: its wire `type`.
#[derive(
    Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum StopDetailsKind {
    /// A [`StopReason::Refusal`].
    #[default]
    Refusal,
    /// A kind this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

impl StopDetails {
    /// Set the refusal [`category`](Self::category).
    pub fn category(mut self, category: impl Into<Cow<'static, str>>) -> Self {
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
/// Adding (`+`) sums *separate* requests. A stream's
/// [`MessageDelta`](crate::stream::Event::MessageDelta) usage is cumulative
/// for the turn, so assembly replaces rather than adds.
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
}

/// The numeric token counters of [`Usage`], flattened on the wire and
/// re-exposed on `Usage` via `Deref`. Split out so the counters stay `Copy`
/// for cheap accumulation even though `Usage` carries strings.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(default)]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TokenCounts {
    /// Number of input tokens used.
    pub input_tokens: u64,
    /// Number of input tokens used to create the cache entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_tokens: Option<u64>,
    /// Cache-write breakdown by TTL. Sent on message-level usage (e.g.
    /// `message_start`); absent on `message_delta` usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation: Option<CacheCreation>,
    /// Number of input tokens read from the cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_tokens: Option<u64>,
    /// Number of output tokens generated.
    pub output_tokens: u64,
    /// Breakdown of [`output_tokens`](Self::output_tokens) — see
    /// [`OutputTokensDetails`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens_details: Option<OutputTokensDetails>,
    /// Server-tool invocation counts (e.g. web searches), when any server tool
    /// ran. See [`ServerMethodDef`](crate::tool::ServerMethodDef).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_tool_use: Option<ServerToolUsage>,
}

impl TokenCounts {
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
    /// deltas don't carry.
    pub(crate) fn apply_delta(&mut self, delta: Self) {
        let reported = |count: u64| (count != 0).then_some(count);
        *self = Self {
            input_tokens: reported(delta.input_tokens)
                .unwrap_or(self.input_tokens),
            cache_creation_input_tokens: delta
                .cache_creation_input_tokens
                .or(self.cache_creation_input_tokens),
            cache_creation: delta.cache_creation.or(self.cache_creation),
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
            thinking_tokens: self.thinking_tokens + rhs.thinking_tokens,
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
}

impl std::ops::Add<ServerToolUsage> for ServerToolUsage {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            web_search_requests: self.web_search_requests
                + rhs.web_search_requests,
            web_fetch_requests: self.web_fetch_requests
                + rhs.web_fetch_requests,
            tool_search_requests: self
                .tool_search_requests
                .map(|c| c + rhs.tool_search_requests.unwrap_or(0))
                .or(rhs.tool_search_requests),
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

    /// Set the [`speed`](Self#structfield.speed) the request ran at.
    pub fn speed(mut self, speed: Speed) -> Self {
        self.speed = Some(speed);
        self
    }

    /// `TokenCounts::apply_delta`, keeping the tier, geo and speed the
    /// delta omits.
    pub(crate) fn apply_delta(&mut self, delta: Self) {
        self.counts.apply_delta(delta.counts);
        self.service_tier = delta.service_tier.or(self.service_tier.take());
        self.inference_geo = delta.inference_geo.or(self.inference_geo.take());
        self.speed = delta.speed.or(self.speed.take());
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
        }
    }
}

impl std::ops::Add<TokenCounts> for TokenCounts {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            input_tokens: self.input_tokens + rhs.input_tokens,
            cache_creation_input_tokens: self
                .cache_creation_input_tokens
                .map(|c| c + rhs.cache_creation_input_tokens.unwrap_or(0))
                .or(rhs.cache_creation_input_tokens),
            cache_creation: match (self.cache_creation, rhs.cache_creation) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            },
            cache_read_input_tokens: self
                .cache_read_input_tokens
                .map(|c| c + rhs.cache_read_input_tokens.unwrap_or(0))
                .or(rhs.cache_read_input_tokens),
            output_tokens: self.output_tokens + rhs.output_tokens,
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
            ephemeral_5m_input_tokens: self.ephemeral_5m_input_tokens
                + rhs.ephemeral_5m_input_tokens,
            ephemeral_1h_input_tokens: self.ephemeral_1h_input_tokens
                + rhs.ephemeral_1h_input_tokens,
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
        for kind in ["refusal", "future_details"] {
            crate::utils::roundtrip::<StopDetails>(&format!(
                r#"{{"type":"{kind}","category":"bio","explanation":"No."}}"#
            ));
        }
        // Saved before the crate kept the type.
        let old: StopDetails =
            serde_json::from_str(r#"{"category":"bio"}"#).unwrap();
        assert_eq!(old, StopDetails::default().category("bio"));
        assert_eq!(old.kind, StopDetailsKind::Refusal);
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

    #[test]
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
    /// (`server_timeout` is real, from the resumable-messages beta.)
    #[test]
    fn an_unknown_stop_reason_round_trips_and_never_finishes() {
        let json = RESPONSE_JSON.replace("end_turn", "server_timeout");
        let mut message: Message = crate::utils::roundtrip(&json);
        let reason = StopReason::Other("server_timeout".into());
        assert_eq!(message.stop_reason, Some(reason));
        assert_eq!(message.disposition(), Disposition::Unknown);
        assert!(matches!(
            message.json::<serde_json::Value>(),
            Err(JsonError::UnknownStopReason(reason))
                if reason == "server_timeout"
        ));
        message.inner.content.push(
            crate::tool::Use::new("name", serde_json::json!({})).with_id("id"),
        );
        assert_eq!(message.tool_uses().count(), 0);
        assert_eq!(message.disposition(), Disposition::Unknown);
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
                StopReason::PauseTurn => Disposition::Paused,
                StopReason::MaxTokens
                | StopReason::ModelContextWindowExceeded => {
                    Disposition::Clipped
                }
                StopReason::SchemaEnforcementFailed => Disposition::Discard,
                StopReason::ToolUse => Disposition::ToolUse,
                StopReason::Other(_) => Disposition::Unknown,
                StopReason::EndTurn
                | StopReason::StopSequence
                | StopReason::Refusal => Disposition::Done,
            };
            assert_eq!(classify(&message, Some(reason)), expected);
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
            inner: prompt::AssistantMessage {
                role: prompt::message::markers::Assistant,
                content,
            },
            model: crate::Id::Sonnet35.into(),
            stop_reason,
            stop_sequence: None,
            stop_details: None,
            usage: Usage::default(),
            container: None,
            diagnostics: None,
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
            inner: prompt::AssistantMessage {
                role: prompt::message::markers::Assistant,
                content: prompt::message::Content::text("Hello, **world**!"),
            },
            model: crate::Id::Sonnet35.into(),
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
        };

        let expected = "### Assistant\n\nHello, **world**!";
        let markdown = message.markdown().unwrap();
        assert_eq!(markdown.as_ref(), expected);
    }

    /// The builder reproduces a wire-deserialized message exactly — the
    /// provider-side construction path (#134) is field-for-field equivalent
    /// to the deserialize path the `Client` uses.
    #[test]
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
}
