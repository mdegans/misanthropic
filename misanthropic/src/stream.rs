//! [`Event`] [`Stream`] for streaming responses from the API as well as
//! associated types and errors only used when streaming.
#![cfg_attr(
    not(test),
    deny(
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::string_slice,
        clippy::todo,
        clippy::unimplemented,
        clippy::unreachable,
        clippy::unwrap_used
    )
)] // What it reads comes from the network: nothing here may panic
use crate::tool;
#[allow(unused_imports)] // `Content`, `request` Used in docs.
use crate::{
    client::AnthropicError,
    key::Sent,
    prompt::{
        self,
        message::{Block, Content},
    },
    response::{
        self, IncompleteBlock, Meta, StopReason, Unknown, UnknownError, Usage,
        meta::Attached, unknown::tagged_or_other,
    },
    sse,
    utils::{debug_by_display, json_error, name},
};
use futures::{StreamExt, pin_mut};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, pin::Pin, task::Poll};

tagged_or_other! {
/// Successful Event from the API. See [`stream::Error`] for errors.
///
/// [`stream::Error`]: Error
#[derive(Debug, Serialize, derive_more::IsVariant)]
#[cfg_attr(any(test, feature = "partial-eq"), derive(PartialEq))]
#[serde(rename_all = "snake_case", tag = "type")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "StreamEvent"))]
// Test-only: `skill_docs::tests` checks each variant is named in the skills.
#[cfg_attr(test, derive(strum::VariantNames))]
#[non_exhaustive]
pub enum Event {
    /// Periodic ping.
    Ping,
    /// [`response::Message`] with empty content. [`MessageDelta`] and
    /// [`Content`] [`Delta`]s must be applied to this message.
    MessageStart {
        /// The message.
        message: response::Message,
    },
    /// The start of a [`Content`] [`Block`]: empty if [`Delta`]s are to fill
    /// it, else whole, like a redacted thought or a server tool's result.
    ContentBlockStart {
        /// Index of the [`Content`] [`Block`] in [`prompt::message::Content`].
        index: usize,
        /// The content block so far.
        content_block: Block,
    },
    /// Content block delta. See [`Event::content_block_delta`].
    #[non_exhaustive]
    ContentBlockDelta {
        /// Index of the [`Content`] [`Block`] in [`prompt::message::Content`].
        index: usize,
        /// Delta to apply to the content block.
        delta: Delta,
        /// Whether the paused response already returned this output, on a
        /// [resumed](crate::Prompt::resume) turn: the incomplete block
        /// arrives again from its start. Assemble it, but don't show it
        /// twice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replayed: Option<bool>,
    },
    /// Content block end. See [`Event::content_block_stop`].
    #[non_exhaustive]
    ContentBlockStop {
        /// Index of the [`Content`] [`Block`] in [`prompt::message::Content`].
        index: usize,
        /// Whether a [resumable](crate::Prompt::resumable) response stopped
        /// inside the block, which then is not part of its content.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        incomplete: Option<bool>,
    },
    /// [`MessageDelta`]. Contains metadata, not [`Content`] [`Delta`]s. Apply
    /// to the [`response::Message`]. See [`Event::message_delta`].
    #[non_exhaustive]
    MessageDelta {
        /// Delta to apply to the [`response::Message`].
        delta: MessageDelta,
        /// The turn's usage so far — cumulative, so it supersedes
        /// [`MessageStart`](Self::MessageStart)'s rather than adding to it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
        /// What the request's context edits did — see
        /// [`Message::context_management`](response::Message::context_management).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_management: Option<Box<response::ContextManagement>>,
        /// Replaces [`MessageStart`](Self::MessageStart)'s
        /// [`input_transformations`]; sent only when another model took over
        /// mid-stream.
        ///
        /// [`input_transformations`]: response::Message::input_transformations
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_transformations: Option<Vec<response::InputTransformation>>,
    },
    /// Message end.
    MessageStop,
    /// Complete [`response::Message`]. Assembled by [`FilterExt::with_message`]
    /// not the API. A call the turn left open (it was [`Clipped`]) is closed
    /// as the non-streaming response closes it — its completed arguments
    /// only — so the message matches its non-streaming twin. But the input of
    /// a tool with [`eager_input_streaming`] can be cut anywhere: a number at
    /// its very end may be the first digits of another.
    ///
    /// [`Clipped`]: response::Disposition::Clipped
    /// [`eager_input_streaming`]: tool::CustomMethodDef::eager_input_streaming
    Message {
        /// The message.
        message: response::Message,
    },
    /// Complete [`tool::Use`]. Assembled by [`FilterExt::with_tool_use`] not
    /// the API. Arrives when the block closes, *before* the turn's
    /// [`StopReason`] — don't run it here; dispatch from [`Event::Message`]
    /// via [`response::Message::tool_uses`].
    ToolUse {
        /// The tool use.
        tool_use: tool::Use,
    },
    /// Complete *server* [`tool::Use`] — a [`ServerToolUse`] block (e.g.
    /// [`web_search`]) the API ran itself. Assembled by
    /// [`FilterExt::with_tool_use`], not the API. Distinct from
    /// [`ToolUse`](Event::ToolUse) so callers can tell that this call was
    /// executed server-side and needs no [`tool::Result`].
    ///
    /// [`ServerToolUse`]: crate::prompt::message::Block::ServerToolUse
    /// [`web_search`]: crate::tool::ServerMethodDef::web_search
    /// [`tool::Result`]: crate::tool::Result
    ServerToolUse {
        /// The server tool use.
        tool_use: tool::Use,
    },
    /// Complete [`tool::Use`] of an MCP server's tool — an
    /// [`McpToolUse`](Block::McpToolUse) block. Like a
    /// [`ServerToolUse`](Event::ServerToolUse) the API runs it, and
    /// [`FilterExt::with_tool_use`] assembles it.
    #[non_exhaustive]
    McpToolUse {
        /// The MCP tool use.
        tool_use: tool::Use,
        /// The [`McpServer::name`](tool::McpServer::name) called.
        server_name: Cow<'static, str>,
    },
    /// A completed element of the outermost JSON array in a [`Text`] block or
    /// a call's input ([`ToolUse`], or a server's or MCP tool's) — see
    /// [`Items`] for the conventional shape.
    /// Assembled by [`FilterExt::with_json`], not the API.
    ///
    /// [`Text`]: Block::Text
    /// [`ToolUse`]: Block::ToolUse
    /// [`Items`]: crate::prompt::Items
    JsonObject {
        /// Index of the [`Content`] [`Block`] the element belongs to.
        index: usize,
        /// The parsed element. Conforms to the schema when
        /// [`output_config`] is set.
        ///
        /// [`output_config`]: crate::Prompt::output_config
        value: serde_json::Value,
    },
}

/// An event of a `type` this crate doesn't know, kept as it came: the API
/// [may add some]. It is no part of the assembled message. See
/// [`FilterExt::deny_unknown`] to stop at one instead.
///
/// [may add some]: <https://platform.claude.com/docs/en/build-with-claude/streaming#other-events>
#[cfg_attr(
    feature = "json-schema",
    schemars(with = "UnknownEvent")
)]
Other(Unknown)

#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
// That is an `ErrorEvent`, an `Err` item.
as TaggedEvent, "Event", refusing "error"
}

/// The schema of [`Event::Other`].
#[cfg(feature = "json-schema")]
struct UnknownEvent;

#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for UnknownEvent {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "UnknownEvent".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        // An error event is an `Err` item, not one of these.
        let known = Event::known_types().iter().chain(&["error"]);
        crate::response::unknown::schema(&known.copied().collect::<Vec<_>>())
    }
}

/// Internal enum for the API result so we don't have to add an error variant to
/// the `Event` enum.
// Transient: parsed and immediately destructured into `Result<Event, Error>`,
// which is sized by `Event` regardless (see `Stream::new`). Boxing here would
// shrink nothing downstream. Permanent allow, not a deferral.
#[allow(clippy::large_enum_variant)]
enum ApiResult {
    /// Successful Event.
    Event(Event),
    /// Error Event.
    Error(ErrorEvent),
}

/// By the `type`, so that the error is about the event at hand.
impl<'de> Deserialize<'de> for ApiResult {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        let value = serde_json::Value::deserialize(deserializer)?;
        match value.get("type").and_then(|kind| kind.as_str()) {
            Some("error") => ErrorEvent::deserialize(value).map(Self::Error),
            _ => Event::deserialize(value).map(Self::Event),
        }
        .map_err(D::Error::custom)
    }
}

/// A wire `error` event — the `data:` payload `{"type":"error","error":{…}}`.
/// Surfaced as [`Error::Anthropic`]; also the typed `Err` arm of the wrapped
/// `*.sse.stream.jsonl` fixtures (see `test/data/README.md`), so captured
/// error frames round-trip through the real error types, not a `Value`.
#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "partial-eq"), derive(PartialEq))]
pub(crate) struct ErrorEvent {
    /// The literal `"type": "error"` tag.
    #[serde(rename = "type")]
    tag: ErrorTag,
    /// The API error.
    pub(crate) error: AnthropicError,
    /// The request's id, which the wire puts beside the error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_id: Option<Cow<'static, str>>,
}

impl From<AnthropicError> for ErrorEvent {
    fn from(mut error: AnthropicError) -> Self {
        Self {
            tag: ErrorTag::Error,
            request_id: error.info_mut().meta.request_id.take(),
            error,
        }
    }
}

impl From<ErrorEvent> for AnthropicError {
    fn from(event: ErrorEvent) -> Self {
        event.error.or_request_id(event.request_id)
    }
}

/// The literal `"error"` tag on an [`ErrorEvent`]. Requiring it on
/// deserialization keeps [`ApiResult`] strict — a payload is only an API error
/// if it says so, not merely because an `error` key appears somewhere.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "partial-eq"), derive(PartialEq))]
#[serde(rename_all = "snake_case")]
enum ErrorTag {
    /// `"error"`.
    #[default]
    Error,
}

tagged_or_other! {
/// A piece to be applied to a [`Content`] [`Block`]: of its text, a tool call's
/// input or a thought, or a signature, a citation or a summary.
#[derive(Clone, Debug, Serialize, PartialEq, Hash)]
#[serde(rename_all = "snake_case", tag = "type")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "StreamDelta"))]
// Test-only: `skill_docs::tests` checks each variant is named in the skills.
#[cfg_attr(test, derive(strum::VariantNames))]
#[non_exhaustive]
pub enum Delta {
    /// Text delta for a [`Text`] [`Content`] [`Block`].
    ///
    /// Serializes as the wire's `text_delta` (the `text` alias is accepted
    /// for backward compatibility), so captured `content_block_delta` frames
    /// round-trip exactly — see `test/data/README.md`.
    ///
    /// [`Text`]: Block::Text
    #[serde(rename = "text_delta", alias = "text")]
    Text {
        /// The text content.
        text: Cow<'static, str>,
    },
    /// JSON delta for the input field of a [`ToolUse`] [`Content`] [`Block`].
    ///
    /// [`ToolUse`]: Block::ToolUse
    #[serde(rename = "input_json_delta")]
    Json {
        /// The JSON delta.
        partial_json: Cow<'static, str>,
    },
    /// Thinking delta. Available with Sonnet 3.7 and newer when
    /// [`Prompt::thinking`] is set.
    ///
    /// [`Prompt::thinking`]: crate::prompt::Prompt::thinking
    #[serde(rename = "thinking_delta")]
    #[non_exhaustive]
    Thought {
        /// The thinking delta.
        thinking: Cow<'static, str>,
        /// Signature, when the thinking is complete. The API sends it apart,
        /// as a [`Delta::Signature`]; [`Delta::merge`] sets it here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<Cow<'static, str>>,
        /// About how many tokens the model has thought since the last
        /// estimate, to show progress by: see [`Self::estimated_tokens`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        estimated_tokens: Option<u64>,
    },
    /// Redacted thinking delta. The API doesn't send it: a
    /// [`Block::RedactedThought`] comes whole in its
    /// [`ContentBlockStart`](Event::ContentBlockStart).
    #[serde(rename = "redacted_thinking_delta")]
    RedactedThought {
        /// Complete signature of a redacted thought.
        signature: Cow<'static, str>,
    },
    /// Signature delta. Available with Sonnet 3.7 and newer when
    /// [`Prompt::thinking`] is set.
    ///
    /// [`Prompt::thinking`]: crate::prompt::Prompt::thinking
    #[serde(rename = "signature_delta")]
    Signature {
        /// Signature of a complete thought. This should be merged with a
        /// [`Delta::Thought`] to complete the thought.
        signature: Cow<'static, str>,
    },
    /// A single [`Citation`] to append to the current [`Text`] block's
    /// citations. Available when a [`Document`] had citations enabled.
    ///
    /// [`Citation`]: crate::prompt::Citation
    /// [`Text`]: crate::prompt::message::Block::Text
    /// [`Document`]: crate::prompt::message::Block::Document
    #[serde(rename = "citations_delta")]
    CitationsDelta {
        /// The citation to append.
        citation: crate::prompt::Citation,
    },
    /// The whole summary of a [`Compaction`] block written at a [`Compact`]
    /// edit's threshold. There is one per block; a block from an on-demand
    /// request arrives complete, with none.
    ///
    /// [`Compaction`]: crate::prompt::message::Block::Compaction
    /// [`Compact`]: crate::prompt::Compact
    #[serde(rename = "compaction_delta")]
    #[non_exhaustive]
    Compaction {
        /// The summary; `None` when the API could not write one.
        #[serde(default)]
        content: Option<Cow<'static, str>>,
        /// Opaque metadata, kept on the block to be sent back.
        #[serde(default)]
        encrypted_content: Option<Cow<'static, str>>,
    },
}

/// A delta of a `type` this crate doesn't know, kept as it came. An
/// assembled message keeps it too: in the block, if that is a
/// [`Block::Other`], else in [`unknown_deltas`].
///
/// [`unknown_deltas`]: response::Message::unknown_deltas
#[cfg_attr(
    feature = "json-schema",
    schemars(with = "UnknownDelta")
)]
Other(Unknown)

#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
as TaggedDelta, "Delta"
}

/// The schema of [`Delta::Other`].
#[cfg(feature = "json-schema")]
struct UnknownDelta;

#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for UnknownDelta {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "UnknownDelta".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        crate::response::unknown::schema(Delta::known_types())
    }
}

/// For providers (see [`response::Message::builder`]) and tests: the variants
/// the API adds fields to.
impl Event {
    /// A [`ContentBlockDelta`](Self::ContentBlockDelta), not
    /// [`replayed`](Self::ContentBlockDelta::replayed).
    pub fn content_block_delta(index: usize, delta: Delta) -> Self {
        Self::ContentBlockDelta {
            index,
            delta,
            replayed: None,
        }
    }

    /// The [`ContentBlockStop`](Self::ContentBlockStop) of a whole block.
    pub fn content_block_stop(index: usize) -> Self {
        Self::ContentBlockStop {
            index,
            incomplete: None,
        }
    }

    /// An [`McpToolUse`](Self::McpToolUse) of the MCP server `server_name`.
    pub fn mcp_tool_use(
        tool_use: tool::Use,
        server_name: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::McpToolUse {
            tool_use,
            server_name: server_name.into(),
        }
    }

    /// A [`MessageDelta`](Self::MessageDelta) with the turn's usage so far.
    pub fn message_delta(
        delta: MessageDelta,
        usage: impl Into<Option<Usage>>,
    ) -> Self {
        Self::MessageDelta {
            delta,
            usage: usage.into(),
            context_management: None,
            input_transformations: None,
        }
    }

    /// The first thing in the event this crate doesn't know, the event
    /// itself included.
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        match self {
            Self::Other(event) => Some(UnknownError::Event {
                kind: event.kind().to_owned(),
            }),
            Self::ContentBlockDelta { delta, .. } => delta.unknown(),
            Self::ContentBlockStart { content_block, .. } => {
                content_block.unknown()
            }
            Self::MessageStart { message } | Self::Message { message } => {
                message.unknown()
            }
            Self::MessageDelta { delta, .. } => {
                delta.stop_reason.as_ref()?.unknown()
            }
            Self::ToolUse { tool_use }
            | Self::ServerToolUse { tool_use }
            | Self::McpToolUse { tool_use, .. } => {
                tool_use.caller.as_ref()?.unknown()
            }
            Self::Ping
            | Self::ContentBlockStop { .. }
            | Self::MessageStop
            | Self::JsonObject { .. } => None,
        }
    }
}

impl Delta {
    /// A piece of a [`Thought`](Self::Thought).
    ///
    /// ```
    /// use misanthropic::stream::Delta;
    ///
    /// let progress = Delta::thought("").with_estimated_tokens(150);
    /// assert_eq!(progress.estimated_tokens(), Some(150));
    /// let whole = Delta::thought("Hm.").with_signature("c2ln");
    /// assert!(whole.thought_complete());
    /// ```
    pub fn thought(thinking: impl Into<Cow<'static, str>>) -> Self {
        Self::Thought {
            thinking: thinking.into(),
            signature: None,
            estimated_tokens: None,
        }
    }

    /// Set the signature that completes a [`thought`](Self::thought). No other
    /// delta has one to set.
    pub fn with_signature(
        mut self,
        complete: impl Into<Cow<'static, str>>,
    ) -> Self {
        if let Self::Thought { signature, .. } = &mut self {
            *signature = Some(complete.into());
        }
        self
    }

    /// Set the [estimate](Self::estimated_tokens) of a
    /// [`thought`](Self::thought). No other delta has one to set.
    pub fn with_estimated_tokens(mut self, tokens: u64) -> Self {
        if let Self::Thought {
            estimated_tokens, ..
        } = &mut self
        {
            *estimated_tokens = Some(tokens);
        }
        self
    }

    /// The whole summary of a [`Compaction`](Self::Compaction).
    pub fn compaction(summary: impl Into<Cow<'static, str>>) -> Self {
        Self::Compaction {
            content: Some(summary.into()),
            encrypted_content: None,
        }
    }
}

/// Error when applying a [`Delta`] to a [`Content`] [`Block`] and the types do
/// not match. Also from [`Delta::merge`].
///
/// It names the kind of the delta, in `Debug` and as JSON too, and doesn't show
/// what is in it.
#[derive(Serialize, thiserror::Error)]
#[error("`{}` cannot be applied to `{to}`.", .from.kind())]
pub struct ContentMismatch {
    /// The delta that failed to apply.
    #[serde(serialize_with = "by_kind")]
    pub from: Delta,
    /// The name of what it doesn't fit.
    pub to: &'static str,
}

/// A `delta` in an error, as JSON: its kind.
fn by_kind<S>(delta: &Delta, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(delta.kind())
}

debug_by_display!(ContentMismatch, DeltaError);

/// Error when applying a [`Delta`]. Like [`ContentMismatch`], it doesn't show
/// what is in it.
#[derive(Serialize, thiserror::Error)]
#[allow(missing_docs)]
#[non_exhaustive]
pub enum DeltaError {
    #[error("Cannot apply delta because: {error}")]
    ContentMismatch { error: ContentMismatch },
    #[error(
        "Cannot apply delta because deserialization failed because: {error}"
    )]
    Parse { error: String },
    /// There is no block to apply the delta to.
    #[error("Cannot apply delta because there is no block to apply it to.")]
    NoBlock {
        #[serde(serialize_with = "by_kind")]
        delta: Delta,
    },
}

impl From<ContentMismatch> for DeltaError {
    fn from(error: ContentMismatch) -> Self {
        Self::ContentMismatch { error }
    }
}

impl Delta {
    /// About how many tokens the model has thought since the last estimate.
    /// Add them up to show how far it has got while there is no text to show:
    ///
    /// ```no_run
    /// # #[cfg(feature = "client")]
    /// # async fn run(
    /// #     client: misanthropic::Client,
    /// # ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// use futures::TryStreamExt;
    /// use misanthropic::{Beta, Prompt, prompt::Thinking, stream::FilterExt};
    ///
    /// let prompt = Prompt::user("How many primes are there below 60?")
    ///     .thinking(Thinking::adaptive());
    /// let client = client.beta(Beta::ThinkingTokenCount);
    ///
    /// let mut deltas = std::pin::pin!(client.stream(prompt).await?.deltas());
    /// let mut thought = 0;
    /// while let Some(delta) = deltas.try_next().await? {
    ///     if let Some(tokens) = delta.estimated_tokens() {
    ///         thought += tokens;
    ///         eprintln!("thinking: {thought} tokens");
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Needs [`Beta::ThinkingTokenCount`], and on most models a
    /// [display](crate::prompt::ThinkingDisplay) other than `Summarized`. The
    /// assembled message doesn't keep them: its usage has the real count, in
    /// [`OutputTokensDetails`]. See [showing progress].
    ///
    /// [`Beta::ThinkingTokenCount`]: crate::Beta::ThinkingTokenCount
    /// [`OutputTokensDetails`]: crate::response::OutputTokensDetails
    /// [showing progress]: <https://platform.claude.com/docs/en/build-with-claude/thinking/reference/blocks#showing-progress>
    pub fn estimated_tokens(&self) -> Option<u64> {
        match self {
            Self::Thought {
                estimated_tokens, ..
            } => *estimated_tokens,
            _ => None,
        }
    }

    /// Which it is, for an error.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Text { .. } => "Delta::Text",
            Self::Json { .. } => "Delta::Json",
            Self::Thought { .. } => "Delta::Thought",
            Self::Signature { .. } => "Delta::Signature",
            Self::RedactedThought { .. } => "Delta::RedactedThought",
            Self::CitationsDelta { .. } => "Delta::CitationsDelta",
            Self::Compaction { .. } => "Delta::Compaction",
            Self::Other(_) => "Delta::Other",
        }
    }

    /// The error that names this delta, if it is an [`Other`](Self::Other),
    /// or its citation, if that is one.
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        match self {
            Self::Other(delta) => Some(UnknownError::Delta {
                kind: delta.kind().to_owned(),
            }),
            Self::CitationsDelta { citation } => citation.unknown(),
            _ => None,
        }
    }

    /// Return true if `self` is a [`Thought`] delta and `signature` is `Some`.
    ///
    /// [`Thought`]: Delta::Thought
    pub fn thought_complete(&self) -> bool {
        matches!(
            self,
            Delta::Thought {
                signature: Some(_),
                ..
            }
        )
    }

    /// Merge another [`Delta`] onto the end of `self`: text onto text, JSON
    /// onto JSON, and a thought, or the signature that completes it, onto an
    /// unsigned thought.
    ///
    /// # Errors
    /// [`ContentMismatch`], which has only the `delta`, for any other pair.
    pub fn merge(mut self, delta: Delta) -> Result<Self, ContentMismatch> {
        match (&mut self, delta) {
            // Text incoming, text already here. Simply append.
            (Delta::Text { text }, Delta::Text { text: delta }) => {
                text.to_mut().push_str(&delta);
            }
            // Dittos for JSON.
            (
                Delta::Json { partial_json },
                Delta::Json {
                    partial_json: delta,
                },
            ) => {
                partial_json.to_mut().push_str(&delta);
            }
            // Case where an incomplete thought is merged with an incomplete
            // thought. This is valid. Simply append.
            (
                Delta::Thought {
                    thinking,
                    signature: None,
                    estimated_tokens,
                },
                Delta::Thought {
                    thinking: delta,
                    // It is not valid to merge a complete thought with anything
                    signature: None,
                    estimated_tokens: more,
                },
            ) => {
                thinking.to_mut().push_str(&delta);
                *estimated_tokens = match (*estimated_tokens, more) {
                    // The server's numbers, which could be any.
                    (Some(a), Some(b)) => Some(a.saturating_add(b)),
                    (a, b) => a.or(b),
                };
            }
            // Case where an incomplete thought is merged with a signature to
            // create a complete thought.
            (
                Delta::Thought { signature, .. },
                Delta::Signature {
                    signature: signature_delta,
                },
            ) => {
                if signature.is_some() {
                    return Err(ContentMismatch {
                        from: Delta::Signature {
                            signature: signature_delta,
                        },
                        to: stringify!(Delta::Thinking),
                    });
                }
                signature.replace(signature_delta);
            }
            // Every other case is a mismatch: the other deltas are a single
            // event each, and nothing says how two of `Other` combine.
            (to, from) => {
                return Err(ContentMismatch {
                    from,
                    to: to.kind(),
                });
            }
        }

        Ok(self)
    }
}

/// Metadata about a message in progress. This does not contain actual text
/// deltas. That's the [`Delta`] in [`Event::ContentBlockDelta`].
///
/// ```rust
/// # use misanthropic::{response::StopReason, stream::MessageDelta};
/// let delta = MessageDelta::default().stop_reason(StopReason::EndTurn);
/// ```
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "partial-eq"), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "MessageDelta"))]
#[non_exhaustive]
pub struct MessageDelta {
    /// Stop reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// Stop sequence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_sequence: Option<Cow<'static, str>>,
    /// Structured stop detail — populated on
    /// [`Refusal`](StopReason::Refusal), and on every stop of a
    /// [resumable](crate::Prompt::resumable) request, explicitly `null`
    /// otherwise. Boxed for the same reason as
    /// [`Message::stop_details`](crate::response::Message::stop_details).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_details: Option<Box<crate::response::StopDetails>>,
    /// The [code execution] container backing this turn — streamed in the
    /// final `message_delta`, *not* `message_start`. Dropping it would make a
    /// streamed [programmatic tool call] impossible to resume (the container
    /// id must be passed back via
    /// [`Prompt::container`](crate::Prompt::container)).
    ///
    /// [code execution]: crate::tool::ServerMethodDef::code_execution
    /// [programmatic tool call]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<Box<crate::response::Container>>,
}

impl MessageDelta {
    /// Set the [`stop_reason`](Self::stop_reason).
    pub fn stop_reason(
        mut self,
        stop_reason: impl Into<Option<StopReason>>,
    ) -> Self {
        self.stop_reason = stop_reason.into();
        self
    }

    /// Set the [`stop_sequence`](Self::stop_sequence).
    pub fn stop_sequence(
        mut self,
        stop_sequence: impl Into<Cow<'static, str>>,
    ) -> Self {
        self.stop_sequence = Some(stop_sequence.into());
        self
    }

    /// Set the [`stop_details`](Self::stop_details).
    pub fn stop_details(
        mut self,
        stop_details: impl Into<Box<crate::response::StopDetails>>,
    ) -> Self {
        self.stop_details = Some(stop_details.into());
        self
    }

    /// Set the [`container`](Self::container).
    pub fn container(
        mut self,
        container: impl Into<Box<crate::response::Container>>,
    ) -> Self {
        self.container = Some(container.into());
        self
    }
}

/// Stream error. This can be JSON parsing errors or errors from the API.
///
/// Its text, its `Debug` and its JSON show no secret of the request, if a server
/// quotes it. An error of assembly doesn't show the content it is about at all,
/// but its kind: a [`delta`](Self::MessageAssembly::delta) is in the field.
#[derive(thiserror::Error)]
// Test-only: `skill_docs::tests` checks each variant is named in the skills.
#[cfg_attr(test, derive(strum::VariantNames))]
#[non_exhaustive]
pub enum Error {
    /// The connection failed.
    #[error("HTTP error: {error}")]
    Stream {
        #[from]
        /// Error from the response body.
        error: reqwest::Error,
    },
    /// JSON parsing error.
    #[error("JSON error: {error}")]
    Parse {
        /// Error from [`serde_json`].
        error: serde_json::Error,
        /// [`sse::Event`] that did not parse.
        event: sse::Event,
    },
    /// Error from the API.
    #[error("API error: {error}")]
    Anthropic {
        /// Error from the API.
        error: AnthropicError,
        /// [`sse::Event`] containing the error.
        event: sse::Event,
    },
    /// Message assembly error (delta without message start, etc).
    #[error("Message assembly error: {message}")]
    MessageAssembly {
        /// Error message.
        message: Cow<'static, str>,
        /// Any delta that failed to apply.
        delta: Option<Delta>,
    },
    /// DeltaError from applying a delta.
    #[error("Delta error: {error}")]
    Delta {
        /// Error from applying a delta.
        #[from]
        error: DeltaError,
    },
    /// JSON assembly error from [`FilterExt::with_json`] — an array element
    /// failed to parse, or the block ended mid-value (e.g. on
    /// [`MaxTokens`]).
    ///
    /// [`MaxTokens`]: crate::response::StopReason::MaxTokens
    #[error("JSON assembly error: {message}")]
    JsonAssembly {
        /// Error message.
        message: Cow<'static, str>,
        /// Index of the [`Content`] [`Block`] that failed.
        index: usize,
    },
    /// The stream ended without [`Event::MessageStop`], or an error to say
    /// why: what came before is not the whole message. A proxy that closes
    /// the connection cleanly does this.
    #[error("The stream ended before `message_stop`: the message is cut short")]
    Unfinished,
    /// One event of the stream was longer than the limit, which a server that
    /// never ends one would reach. The stream ends here. For `Client::stream`,
    /// `Client::buffer_limit` sets the limit, and
    /// [`sse::Parser::with_limit`] for a stream of your own.
    #[error("{error}, which `Client::buffer_limit` sets")]
    TooLong {
        /// It has the limit.
        #[from]
        error: sse::TooLong,
    },
    /// Something this crate doesn't know, from [`FilterExt::deny_unknown`].
    /// The stream ends here.
    #[error(transparent)]
    Unknown {
        /// What it was.
        #[from]
        error: UnknownError,
    },
}

/// The serialized shape of an [`Error`], tagged by `type`. Some of the wrapped
/// errors don't implement `Serialize`, so they ride as their message. It is what
/// `Debug` shows too.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ErrorRepr<'a> {
    Stream {
        message: String,
    },
    Parse {
        message: String,
        event: EventRepr<'a>,
    },
    Anthropic {
        message: String,
        error: &'a AnthropicError,
        event: EventRepr<'a>,
    },
    MessageAssembly {
        message: String,
        /// Its kind.
        delta: Option<&'static str>,
    },
    Delta {
        message: String,
        error: &'a DeltaError,
    },
    JsonAssembly {
        message: String,
        index: usize,
    },
    Unfinished {
        message: String,
    },
    TooLong {
        message: String,
        limit: usize,
    },
    Unknown {
        message: String,
        error: &'a UnknownError,
    },
}

/// An [`sse::Event`], which isn't `Serialize` itself.
#[derive(Debug, Serialize)]
struct EventRepr<'a> {
    event: &'a str,
    data: &'a str,
    id: &'a str,
    retry: Option<std::time::Duration>,
}

impl<'a> From<&'a sse::Event> for EventRepr<'a> {
    fn from(event: &'a sse::Event) -> Self {
        Self {
            event: &event.event,
            data: &event.data,
            id: &event.id,
            retry: event.retry,
        }
    }
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.repr().fmt(f)
    }
}

impl Serialize for Error {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.repr().serialize(serializer)
    }
}

impl Error {
    fn repr(&self) -> ErrorRepr<'_> {
        let message = self.to_string();
        match self {
            Error::Stream { .. } => ErrorRepr::Stream { message },
            Error::Parse { event, .. } => ErrorRepr::Parse {
                message,
                event: event.into(),
            },
            Error::Anthropic { error, event } => ErrorRepr::Anthropic {
                message,
                error,
                event: event.into(),
            },
            Error::MessageAssembly { delta, .. } => {
                let delta = delta.as_ref().map(Delta::kind);
                ErrorRepr::MessageAssembly { message, delta }
            }
            Error::Delta { error } => ErrorRepr::Delta { message, error },
            Error::JsonAssembly { index, .. } => ErrorRepr::JsonAssembly {
                message,
                index: *index,
            },
            Error::Unfinished => ErrorRepr::Unfinished { message },
            Error::TooLong { error } => ErrorRepr::TooLong {
                message,
                limit: error.limit,
            },
            Error::Unknown { error } => ErrorRepr::Unknown { message, error },
        }
    }
}

impl From<sse::Error<reqwest::Error>> for Error {
    fn from(error: sse::Error<reqwest::Error>) -> Self {
        match error {
            sse::Error::Stream(error) => error.into(),
            sse::Error::TooLong(error) => error.into(),
        }
    }
}

/// A raw `data:` payload held for the [recorder](Stream::record): `Ok` for an
/// event line, `Err` for a wire `{"type":"error"}` line — the two arms of the
/// wrapped fixture format (see `test/data/README.md`). Pure bytes, never
/// re-serialized through our types (that would hide dropped fields, the exact
/// drift recordings exist to catch).
type RawLine = std::result::Result<String, String>;

/// One inner item: the parsed event (or error) plus the raw payload bytes the
/// [recorder](Stream::record) writes, when there are any.
type Recorded = (Result<Event, Error>, Option<RawLine>);

/// Stream of [`Event`]s or [`Error`]s. One that ends before
/// [`Event::MessageStop`] ends with [`Error::Unfinished`], unless an error from
/// the API or the connection, or an event [too long](Error::TooLong), says why.
pub struct Stream {
    inner: Pin<Box<dyn futures::Stream<Item = Recorded> + Send + 'static>>,
    recorder: Option<Recorder>,
    meta: Attached,
    /// Whether an end now would go unexplained: no [`Event::MessageStop`]
    /// yet, nor an error that can end a stream.
    unfinished: bool,
}

/// The [`Stream::record`] sink and its write-ahead state machine.
struct Recorder {
    writer: Pin<Box<dyn futures::io::AsyncWrite + Send>>,
    state: RecordState,
}

/// Where the recorder is between events. The held item is yielded only once
/// its line is written *and flushed* — everything the consumer has seen is
/// already durably handed to the OS.
enum RecordState {
    /// Nothing pending.
    Idle,
    /// Writing `line` (from `written`) ahead of yielding `item`.
    Writing {
        line: Vec<u8>,
        written: usize,
        item: Option<Result<Event, Error>>,
    },
    /// Flushing the line ahead of yielding `item`.
    Flushing { item: Option<Result<Event, Error>> },
    /// The inner stream ended: closing the writer before yielding `None`.
    Closing,
}

impl Recorder {
    /// Drive the pending write/flush/close. `Ready(Some(item))` hands back the
    /// item now safe to yield; `Ready(None)` means the close finished. An
    /// `Err` carries the failed item (or `None` mid-close) so the caller can
    /// still yield it — a disk problem must not poison the conversation.
    #[allow(clippy::type_complexity)]
    fn poll(
        &mut self,
        cx: &mut std::task::Context,
    ) -> Poll<
        std::result::Result<
            Option<Result<Event, Error>>,
            (std::io::Error, Option<Result<Event, Error>>),
        >,
    > {
        loop {
            match &mut self.state {
                RecordState::Idle => return Poll::Ready(Ok(None)),
                RecordState::Writing {
                    line,
                    written,
                    item,
                } => {
                    // `None` past the end: a writer that says it took more
                    // than it was given has it all.
                    while let Some(rest) =
                        line.get(*written..).filter(|rest| !rest.is_empty())
                    {
                        match self.writer.as_mut().poll_write(cx, rest) {
                            Poll::Ready(Ok(n)) if n > 0 => {
                                *written = written.saturating_add(n);
                            }
                            // `Ok(0)`: it can take no more, ever.
                            Poll::Ready(result) => {
                                let e = result.err().unwrap_or_else(|| {
                                    std::io::ErrorKind::WriteZero.into()
                                });
                                let item = item.take();
                                self.state = RecordState::Idle;
                                return Poll::Ready(Err((e, item)));
                            }
                            Poll::Pending => return Poll::Pending,
                        }
                    }
                    self.state = RecordState::Flushing { item: item.take() };
                }
                RecordState::Flushing { item } => {
                    match self.writer.as_mut().poll_flush(cx) {
                        Poll::Ready(Ok(())) => {
                            let item = item.take();
                            self.state = RecordState::Idle;
                            return Poll::Ready(Ok(item));
                        }
                        Poll::Ready(Err(e)) => {
                            let item = item.take();
                            self.state = RecordState::Idle;
                            return Poll::Ready(Err((e, item)));
                        }
                        Poll::Pending => return Poll::Pending,
                    }
                }
                RecordState::Closing => {
                    return match self.writer.as_mut().poll_close(cx) {
                        Poll::Ready(Ok(())) => Poll::Ready(Ok(None)),
                        Poll::Ready(Err(e)) => Poll::Ready(Err((e, None))),
                        Poll::Pending => Poll::Pending,
                    };
                }
            }
        }
    }

    /// Queue `raw` (wrapped, one jsonl line) ahead of yielding `item`.
    fn enqueue(&mut self, raw: RawLine, item: Result<Event, Error>) {
        // Pure text concatenation, mirroring `test/data/capture.sh`.
        let (tag, data) = match &raw {
            Ok(data) => ("{\"Ok\":", data),
            Err(data) => ("{\"Err\":", data),
        };
        let mut line = Vec::with_capacity(tag.len() + data.len() + 2);
        line.extend_from_slice(tag.as_bytes());
        // An event of several `data:` lines is one line here. JSON reads a
        // tab as it does a newline: space between tokens, an error in a
        // string.
        line.extend(data.bytes().map(|b| if b == b'\n' { b'\t' } else { b }));
        line.extend_from_slice(b"}\n");
        self.state = RecordState::Writing {
            line,
            written: 0,
            item: Some(item),
        };
    }
}

static_assertions::assert_impl_all!(Stream: futures::Stream, Send);

/// `event`, for an error, without the secrets that were `sent`.
fn unquoted(event: sse::Event, sent: &Sent) -> sse::Event {
    sse::Event {
        event: sent.shown(&event.event).into_owned(),
        data: sent.redacted(&event.data),
        id: sent.shown(&event.id).into(),
        retry: event.retry,
    }
}

impl Stream {
    /// Create a new stream from [`sse::events`] or a similar stream of
    /// [`sse::Event`]s.
    // `stream::Error` is 136 B, but `Result<Event, Error>` is sized by the
    // `Event` success variant (184 B) regardless, so boxing the error wouldn't
    // shrink it. Permanent allow, not a deferral.
    #[allow(clippy::result_large_err)]
    pub fn new<S>(stream: S) -> Self
    where
        S: futures::Stream<
                Item = Result<sse::Event, sse::Error<reqwest::Error>>,
            > + Send
            + 'static,
    {
        Self::answering(Sent::default(), stream)
    }

    /// [`Self::new`], for the answer to what was `sent`: no error has a text
    /// that quotes a secret in it.
    #[allow(clippy::result_large_err)] // As above.
    pub(crate) fn answering<S>(sent: Sent, stream: S) -> Self
    where
        S: futures::Stream<
                Item = Result<sse::Event, sse::Error<reqwest::Error>>,
            > + Send
            + 'static,
    {
        Self {
            // Fused, as it's polled again after `Error::Unfinished`.
            inner: Box::pin(stream.fuse().map(move |event| match event {
                Ok(event) => {
                    #[cfg(feature = "log")]
                    log::trace!(
                        "Event: {}: {}",
                        sent.shown(&event.event),
                        sent.redacted(&event.data)
                    );

                    // The raw `data:` bytes ride alongside the parsed item
                    // for the recorder. The success arm *moves* them (the
                    // wire event is dropped anyway — recording or not, the
                    // cost is zero); the error arms clone because the wire
                    // event is preserved inside the `Error`.
                    match serde_json::from_str::<ApiResult>(&event.data) {
                        Ok(ApiResult::Event(parsed)) => {
                            (Ok(parsed), Some(Ok(event.data)))
                        }
                        Ok(ApiResult::Error(error)) => {
                            let mut error = AnthropicError::from(error);
                            error.leave_out(&sent);
                            let raw = event.data.clone();
                            let event = unquoted(event, &sent);
                            (
                                Err(Error::Anthropic { error, event }),
                                Some(Err(raw)),
                            )
                        }
                        // A payload our types can't parse is the single most
                        // valuable thing to record — wrapped `Ok`, it's still
                        // an event line, just one we don't model (yet).
                        Err(error) => {
                            let error = sent.parse_error(error);
                            let raw = event.data.clone();
                            let event = unquoted(event, &sent);
                            (Err(Error::Parse { error, event }), Some(Ok(raw)))
                        }
                    }
                }
                Err(error) => {
                    #[cfg(feature = "log")]
                    log::error!("Stream error: {:?}", error);
                    // Transport errors have no payload line — `capture.sh`
                    // wouldn't have one either.
                    (Err(error.into()), None)
                }
            })),
            recorder: None,
            meta: Attached::default(),
            unfinished: true,
        }
    }

    /// The end: [`Error::Unfinished`] first, unless it is explained.
    fn end(&mut self) -> Poll<Option<Result<Event, Error>>> {
        Poll::Ready(
            std::mem::take(&mut self.unfinished)
                .then_some(Err(Error::Unfinished)),
        )
    }

    /// The [`Meta`]data of the HTTP response: its request id, and the rate
    /// limits as they were when the stream opened. There before the first
    /// event, and also on the [message](response::Message::meta) that
    /// [`Event::MessageStart`] opens and [`FilterExt::with_message`]
    /// assembles.
    ///
    /// ```rust,no_run
    /// # use misanthropic::Prompt;
    /// # #[cfg(feature = "client")]
    /// # async fn example(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// let stream = client.stream(Prompt::user("Hi!")).await?;
    /// if let Some(id) = &stream.meta().request_id {
    ///     println!("request {id}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn meta(&self) -> &Meta {
        self.meta.get()
    }

    /// Attach this [`Meta`]data, for a stream made with [`Self::new`].
    pub fn with_meta(mut self, meta: Meta) -> Self {
        self.meta = meta.into();
        self
    }

    /// Tee every raw `data:` payload into `writer` as one wrapped
    /// `{"Ok": <event>}` / `{"Err": <error event>}` jsonl line — the
    /// `*.sse.stream.jsonl` fixture format (see `test/data/README.md`),
    /// written by pure text concatenation, never re-serialized through the
    /// crate's own types. Point a long-running app at a file and every rare
    /// wire shape it ever encounters lands on disk already fixture-shaped.
    ///
    /// Each line is written **and flushed before its event is yielded**, so
    /// everything the consumer has seen is already handed to the OS — a
    /// recording survives the process dying mid-stream, which is exactly
    /// when the interesting shapes appear. (Flush is not fsync: it's a
    /// userspace-to-kernel push, microseconds against network-paced events.)
    /// The writer is closed when the stream ends.
    ///
    /// A write error stops the recording (logged on the `log` feature) but
    /// never poisons the stream itself: the conversation outlives a full
    /// disk. Payloads our types fail to parse are still recorded — those
    /// are the lines the fixtures exist to catch.
    ///
    /// This is what was received, to the byte, but for an event sent as
    /// several `data:` lines (Anthropic sends one): the newlines between them
    /// are written as tabs, which are the same to JSON. Unlike in an error or
    /// the log, a secret that a line quotes is not left out.
    pub fn record<W>(mut self, writer: W) -> Self
    where
        W: futures::io::AsyncWrite + Send + 'static,
    {
        self.recorder = Some(Recorder {
            writer: Box::pin(writer),
            state: RecordState::Idle,
        });
        self
    }

    /// Replay a [`record`](Self::record)ing (or a checked-in
    /// `*.sse.stream.jsonl` fixture) through the **real** parse path, exactly
    /// as the live wire would arrive: each line is unwrapped back to its raw
    /// `data:` payload bytes and fed through the same machinery as
    /// [`new`](Self::new). Total on purpose — a line that doesn't match the
    /// wrapped format passes through as raw payload and surfaces downstream
    /// as a typed [`Error::Parse`], so a corrupt recording fails loudly
    /// in-stream rather than silently dropping lines.
    pub fn replay(jsonl: &str) -> Self {
        let events: Vec<_> = jsonl
            .lines()
            .map(|line| {
                let data = line
                    .strip_prefix("{\"Ok\":")
                    .or_else(|| line.strip_prefix("{\"Err\":"))
                    .and_then(|rest| rest.strip_suffix('}'))
                    .unwrap_or(line);
                Ok(sse::Event {
                    event: String::new(),
                    data: data.to_string(),
                    id: "".into(),
                    retry: None,
                })
            })
            .collect();
        Self::new(futures::stream::iter(events))
    }
}

impl futures::Stream for Stream {
    type Item = Result<Event, Error>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context,
    ) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            // Drive any pending write/flush/close ahead of new work — the
            // held item yields only once its line is durably written.
            if let Some(recorder) = this.recorder.as_mut() {
                let closing = matches!(recorder.state, RecordState::Closing);
                match recorder.poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Ok(Some(item))) => {
                        return Poll::Ready(Some(item));
                    }
                    Poll::Ready(Ok(None)) if closing => {
                        // The close finished: the recording is complete.
                        this.recorder = None;
                        return this.end();
                    }
                    Poll::Ready(Ok(None)) => {} // idle: poll the inner stream
                    Poll::Ready(Err((_error, item))) => {
                        #[cfg(feature = "log")]
                        log::error!("stream recording failed: {_error}");
                        // A disk problem must not poison the conversation:
                        // stop recording, keep streaming.
                        this.recorder = None;
                        match item {
                            Some(item) => return Poll::Ready(Some(item)),
                            None if closing => return this.end(),
                            None => {}
                        }
                    }
                }
            }

            match this.inner.as_mut().poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => match this.recorder.as_mut() {
                    // Close the writer before reporting the end.
                    Some(recorder) => {
                        recorder.state = RecordState::Closing;
                    }
                    None => return this.end(),
                },
                Poll::Ready(Some((mut item, raw))) => {
                    if let Ok(Event::MessageStart { message }) = &mut item {
                        message.meta = this.meta.clone();
                    }
                    match &item {
                        Ok(Event::MessageStart { .. }) => {
                            this.unfinished = true;
                        }
                        Ok(Event::MessageStop)
                        | Err(
                            Error::Anthropic { .. }
                            | Error::Stream { .. }
                            | Error::TooLong { .. },
                        ) => {
                            this.unfinished = false;
                        }
                        _ => {}
                    }
                    match (this.recorder.as_mut(), raw) {
                        (Some(recorder), Some(raw)) => {
                            recorder.enqueue(raw, item);
                            // Loop: drive the write before yielding.
                        }
                        (_, _) => return Poll::Ready(Some(item)),
                    }
                }
            }
        }
    }
}

/// Incremental scanner yielding each completed element of the outermost JSON
/// array as its bytes arrive. The target array is the first one opened at the
/// root or as a direct value of the root object — the shape [`Items`]
/// serializes to. Drives [`FilterExt::with_json`].
///
/// [`Items`]: crate::prompt::Items
#[derive(Debug, Default)]
struct ArrayScanner {
    /// Bytes seen so far for the block.
    buf: String,
    /// Scan cursor into [`buf`](Self::buf). Structural bytes are ASCII, so
    /// it always lands on a char boundary.
    pos: usize,
    /// Open `{` / `[` containers at the cursor.
    depth: usize,
    in_string: bool,
    escaped: bool,
    /// [`depth`](Self::depth) of elements inside the target array, once
    /// found. Cleared when the array closes so a sibling array can't
    /// re-target.
    element_depth: Option<usize>,
    /// Offset of the first byte of the element being scanned.
    element_start: Option<usize>,
    /// Offset after its last byte, once it closed itself and was yielded.
    /// Only whitespace may follow, up to the delimiter.
    element_end: Option<usize>,
    /// The target array closed cleanly.
    done: bool,
    /// An element failed to parse; scanning is abandoned.
    failed: bool,
}

impl ArrayScanner {
    /// Feed a chunk, returning the elements it completed. One that fails to
    /// parse is the last.
    fn feed(
        &mut self,
        chunk: &str,
    ) -> Vec<Result<serde_json::Value, serde_json::Error>> {
        self.buf.push_str(chunk);
        let mut out = Vec::new();

        while !self.failed
            && let Some(&b) = self.buf.as_bytes().get(self.pos)
        {
            let i = self.pos;
            self.pos += 1;

            if self.in_string {
                if self.escaped {
                    self.escaped = false;
                } else if b == b'\\' {
                    self.escaped = true;
                } else if b == b'"' {
                    self.in_string = false;
                    out.extend(self.close_element(i + 1));
                }
                continue;
            }

            match b {
                b'"' => {
                    self.start_element(i);
                    self.in_string = true;
                }
                b'{' => {
                    self.start_element(i);
                    self.depth += 1;
                }
                b'[' => {
                    if !self.done
                        && self.element_depth.is_none()
                        && self.depth <= 1
                    {
                        // The first root-or-root-field array: the target.
                        self.depth += 1;
                        self.element_depth = Some(self.depth);
                    } else {
                        self.start_element(i);
                        self.depth += 1;
                    }
                }
                b'}' => {
                    self.depth = self.depth.saturating_sub(1);
                    out.extend(self.close_element(i + 1));
                }
                b']' => {
                    if self.element_depth == Some(self.depth) {
                        // Closes the target array.
                        out.extend(self.delimit_element(i));
                        self.element_depth = None;
                        self.done = true;
                    }
                    self.depth = self.depth.saturating_sub(1);
                    out.extend(self.close_element(i + 1));
                }
                b',' => {
                    if self.element_depth == Some(self.depth) {
                        out.extend(self.delimit_element(i));
                    }
                }
                b' ' | b'\t' | b'\n' | b'\r' => {}
                _ => self.start_element(i),
            }
        }

        out
    }

    /// Mark `i` as the start of an element when the cursor sits directly
    /// inside the target array and no element is in progress.
    fn start_element(&mut self, i: usize) {
        if self.element_depth == Some(self.depth)
            && self.element_start.is_none()
        {
            self.element_start = Some(i);
        }
    }

    /// The element, if it is a string, object or array that ended at `end`:
    /// whole without waiting for the delimiter.
    fn close_element(
        &mut self,
        end: usize,
    ) -> Option<Result<serde_json::Value, serde_json::Error>> {
        if self.element_depth != Some(self.depth) || self.element_end.is_some()
        {
            return None;
        }
        let start = self.element_start?;
        self.element_end = Some(end);
        Some(self.parse(start, end))
    }

    /// The element the delimiter at `end` ends, unless it closed itself: then
    /// only the error, if there is more to it.
    fn delimit_element(
        &mut self,
        end: usize,
    ) -> Option<Result<serde_json::Value, serde_json::Error>> {
        let start = self.element_start.take()?;
        let closed = self.element_end.take();
        closed
            .is_none_or(|closed| {
                // Never `None`: both are next to an ASCII byte, in order.
                self.buf.get(closed..end).is_none_or(|rest| {
                    !rest.trim_matches([' ', '\t', '\n', '\r']).is_empty()
                })
            })
            .then(|| self.parse(start, end))
    }

    /// Parse one element's bytes, abandoning the scan on failure.
    fn parse(
        &mut self,
        start: usize,
        end: usize,
    ) -> Result<serde_json::Value, serde_json::Error> {
        // Never `None`: both are next to an ASCII byte, or at the first byte of
        // a character that starts an element. It would be an error, not a
        // panic: no JSON is empty.
        serde_json::from_str(self.buf.get(start..end).unwrap_or_default())
            .inspect_err(|_| self.failed = true)
    }

    /// Whether the block ended mid-value — e.g. cut off by
    /// [`MaxTokens`](StopReason::MaxTokens). Parse failures already
    /// surfaced, so they don't count.
    fn is_truncated(&self) -> bool {
        !self.failed && (self.depth > 0 || self.in_string)
    }
}

/// One block's JSON, as [`FilterExt::with_json`] scans it.
struct BlockScan {
    /// Index of the block.
    index: usize,
    scanner: ArrayScanner,
    /// The input a call started with. It stands unless deltas replace it.
    input: Option<String>,
}

impl BlockScan {
    /// Scan a chunk: an [`Event::JsonObject`] for each element it completed,
    /// up to one that fails to parse.
    // As for `Stream::new`: `Event` sizes the `Result` anyway.
    #[allow(clippy::result_large_err)]
    fn feed(&mut self, chunk: &str) -> Vec<Result<Event, Error>> {
        let index = self.index;
        self.scanner
            .feed(chunk)
            .into_iter()
            .map(|element| match element {
                Ok(value) => Ok(Event::JsonObject { index, value }),
                Err(error) => Err(Error::JsonAssembly {
                    message: format!(
                        "Array element does not parse: {}",
                        json_error(&error)
                    )
                    .into(),
                    index,
                }),
            })
            .collect()
    }

    /// The block's end: the elements of a call that came whole in its start,
    /// and the error if it ended mid-value. One the wire never `closed` was
    /// cut off, so for it no JSON at all is that too.
    #[allow(clippy::result_large_err)] // As above.
    fn end(mut self, closed: bool) -> Vec<Result<Event, Error>> {
        let whole = self.input.take().filter(|_| self.scanner.buf.is_empty());
        let mut items =
            whole.map(|input| self.feed(&input)).unwrap_or_default();
        if self.scanner.is_truncated()
            || !closed && self.scanner.buf.trim().is_empty()
        {
            items.push(Err(Error::JsonAssembly {
                message: "Block ended mid-JSON (truncated output?)".into(),
                index: self.index,
            }));
        }
        items
    }
}

/// Whether a call's `input` can be loaded again as part of a saved message:
/// that has three levels around it. See [`MAX_DEPTH`](crate::utils::MAX_DEPTH).
fn is_loadable(input: &serde_json::Value) -> bool {
    crate::utils::json_depth(input) <= crate::utils::MAX_DEPTH - 3
}

/// Close a tool input the turn ended without closing — a `max_tokens` clip
/// — as the non-streaming path does. The wire stops at a member boundary, so
/// normally only brackets are missing: the input with its open containers
/// closed, a trailing scalar kept (with `eager_input_streaming` the wire can
/// stop inside a number, and nothing here can tell). Failing that, the
/// completed members only — a member cut mid-value is dropped whole. `None`
/// when nothing completed.
fn close_partial(json: &str) -> Option<serde_json::Value> {
    /// An open container. A string ending in an object's `key` position is
    /// a key, not a completed member.
    enum Frame {
        Object { key: bool },
        Array,
    }

    /// Deeper than [`serde_json`] reads, so nothing with this in it parses,
    /// whatever closes it.
    const TOO_DEEP: usize = 128;

    if let Ok(value) = serde_json::from_str(json) {
        return Some(value);
    }

    let closers = |stack: &[Frame]| -> String {
        stack
            .iter()
            .rev()
            .map(|frame| match frame {
                Frame::Object { .. } => '}',
                Frame::Array => ']',
            })
            .collect()
    };
    // Whether a value ending here is a member value or an array element.
    let completes = |stack: &[Frame]| {
        matches!(
            stack.last(),
            Some(Frame::Object { key: false } | Frame::Array)
        )
    };

    let mut stack = Vec::new();
    // The last offset where every value before it is complete, and the
    // closers its open containers need.
    let mut cut: Option<(usize, String)> = None;
    let (mut in_string, mut escaped) = (false, false);
    // Start of a number or literal in progress.
    let mut scalar: Option<usize> = None;

    for (i, b) in json.bytes().enumerate() {
        if in_string {
            match (escaped, b) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => {
                    in_string = false;
                    if completes(&stack) {
                        cut = Some((i + 1, closers(&stack)));
                    }
                }
                _ => {}
            }
            continue;
        }
        // A scalar ends at the first delimiter: until then, a number could
        // still grow.
        let delimits =
            b.is_ascii_whitespace() || matches!(b, b',' | b'}' | b']');
        if delimits && scalar.take().is_some() && completes(&stack) {
            cut = Some((i, closers(&stack)));
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                stack.push(match b {
                    b'{' => Frame::Object { key: true },
                    _ => Frame::Array,
                });
                // Nor is it worth the time: the closers are made again for
                // each value, and there can be a million brackets.
                if stack.len() > TOO_DEEP {
                    return None;
                }
                cut = Some((i + 1, closers(&stack)));
            }
            b'}' | b']' => {
                stack.pop();
                if completes(&stack) {
                    cut = Some((i + 1, closers(&stack)));
                }
            }
            b':' | b',' => {
                if let Some(Frame::Object { key }) = stack.last_mut() {
                    *key = b == b',';
                }
            }
            b if b.is_ascii_whitespace() => {}
            _ => {
                let start = *scalar.get_or_insert(i);
                // A literal can't grow: complete on its last byte. Bytes,
                // not `str`: `i` may sit inside a multi-byte char.
                let literal = json.as_bytes().get(start..=i);
                if matches!(literal, Some(b"true" | b"false" | b"null"))
                    && completes(&stack)
                {
                    scalar = None;
                    cut = Some((i + 1, closers(&stack)));
                }
            }
        }
    }

    // The wire's shape: only brackets missing.
    if !in_string
        && let Ok(value) =
            serde_json::from_str(&format!("{json}{}", closers(&stack)))
    {
        return Some(value);
    }

    // `end` follows an ASCII byte or sits on one: a char boundary.
    let (end, closers) = cut?;
    serde_json::from_str(&format!("{}{closers}", json.get(..end)?)).ok()
}

/// What [`assemble_tool_uses`] yields.
// One at a time, on the stack: boxing `Event` would cost every event an
// allocation.
#[allow(clippy::large_enum_variant)]
enum Assembled {
    /// An event to pass on, a completed call included.
    Event(Result<Event, Error>),
    /// A call a [clip](response::Disposition::Clipped) left open, its input
    /// closed by [`close_partial`]. Never shown as a completed call.
    Open(Block),
    /// A call a [resumable](crate::Prompt::resumable) response stopped
    /// inside. Never shown as a completed call.
    Incomplete(IncompleteBlock),
    /// An unknown delta for a call, which is dropped, as its input can't be
    /// known. The error comes after the first of them, as an event.
    Unplaced(Delta),
}

/// Who runs the call [`assemble_tool_uses`] is assembling.
#[derive(Clone)]
enum CallKind {
    /// The caller: a [`Block::ToolUse`].
    Client,
    /// The API: a [`Block::ServerToolUse`].
    Server,
    /// The API, on the named MCP server: a [`Block::McpToolUse`].
    Mcp(Cow<'static, str>),
}

impl CallKind {
    /// The [`Block`] of this kind for `call`.
    fn block(&self, call: tool::Use) -> Block {
        match self {
            Self::Client => Block::ToolUse { call },
            Self::Server => Block::ServerToolUse { call },
            Self::Mcp(server_name) => Block::McpToolUse {
                call,
                server_name: server_name.clone(),
            },
        }
    }
}

/// Whether `error` stands for a piece of the stream that was lost, while the
/// rest goes on: then what is missing for it is another error. An error the API
/// sends, or an adapter found, takes the place of nothing.
fn is_loss(error: &Error) -> bool {
    matches!(error, Error::Parse { .. } | Error::Stream { .. })
}

/// Whether `error`, if nothing follows it, says why the stream ended. That a
/// block or a call was still open then needs no error of its own.
fn explains_end(error: &Error) -> bool {
    matches!(
        error,
        Error::Anthropic { .. }
            | Error::Stream { .. }
            | Error::TooLong { .. }
            | Error::Unfinished
    )
}

/// Whether what a lost piece leaves behind is to be said only if the stream goes
/// on: after a connection that broke, it seldom does, and then the `error` says
/// all there is to say.
fn may_end(error: &Error) -> bool {
    is_loss(error) && explains_end(error)
}

/// Assemble tool calls from their deltas: [`FilterExt::with_tool_use`]'s
/// engine, which also flushes a call a clip left open for
/// [`FilterExt::with_message_ip`] to seat.
fn assemble_tool_uses<S>(stream: S) -> impl futures::Stream<Item = Assembled>
where
    S: futures::Stream<Item = Result<Event, Error>> + Send,
{
    async_stream::stream! {
        let mut call: Option<tool::Use> = None;
        // Which block is being assembled, so we emit the matching `Event`
        // variant at the block's end.
        let mut kind = CallKind::Client;
        let mut input = String::new();
        // Index of the open block, if it is one we don't know, which keeps its
        // own input deltas.
        let mut unknown: Option<usize> = None;
        // Index of a block whose input was refused, as no call is open.
        let mut refused: Option<usize> = None;
        // Whether the open block is a call dropped, for a delta that is no
        // input or a lost one: the rest of it goes too.
        let mut is_dropped = false;
        // That a call was dropped for an error that [`may_end`] the stream: held
        // back until it goes on.
        let mut lost: Option<Error> = None;

        // A clipped call: flushed with whatever completed. No deltas means
        // the start's input stands.
        let open = |mut call: tool::Use, input: &str, kind: &CallKind| {
            if let Some(input) = close_partial(input).filter(is_loadable) {
                call.input = input;
            }
            Assembled::Open(kind.block(call))
        };

        pin_mut!(stream);

        while let Some(result) = stream.next().await {
            if let Some(error) =
                lost.take_if(|_| !result.as_ref().is_err_and(explains_end))
            {
                yield Assembled::Event(Err(error));
            }

            // A call still open when its turn moves on is seated only if a
            // clip explains it: a stop reason that is `Clipped`. Anything
            // else — no stop reason to vouch for it — is dropped, lest an
            // unreported stop read as a dispatchable call.
            if let Ok(
                event @ (Event::ContentBlockStart { .. }
                | Event::MessageDelta { .. }
                | Event::MessageStop),
            ) = &result
                && let Some(call) = call.take()
                && let Event::MessageDelta {
                    delta: MessageDelta {
                        stop_reason: Some(
                            StopReason::MaxTokens
                            | StopReason::ModelContextWindowExceeded
                            | StopReason::ServerTimeout
                        ),
                        ..
                    },
                    ..
                } = event
            {
                yield open(call, &input, &kind);
            }

            if let Ok(Event::ContentBlockStart { index, content_block }) =
                &result
            {
                unknown = content_block.is_other().then_some(*index);
                refused = None;
                is_dropped = false;
            }

            match result {
                Ok(Event::ContentBlockStart {
                    content_block: Block::ToolUse { call: empty }, .. }) => {
                    input.clear();
                    call = Some(empty);
                    kind = CallKind::Client;
                }
                Ok(Event::ContentBlockStart {
                    content_block: Block::ServerToolUse { call: empty }, .. }) => {
                    input.clear();
                    call = Some(empty);
                    kind = CallKind::Server;
                }
                Ok(Event::ContentBlockStart {
                    content_block: Block::McpToolUse {
                        call: empty, server_name
                    }, .. }) => {
                    input.clear();
                    call = Some(empty);
                    kind = CallKind::Mcp(server_name);
                }
                Ok(Event::ContentBlockDelta {
                    index, delta: Delta::Json { partial_json }, ..
                }) if unknown != Some(index) => {
                    if call.is_some() {
                        input.push_str(&partial_json);
                    } else if !is_dropped
                        && refused.replace(index) != Some(index)
                    {
                        // The call's own start was lost, or there never was
                        // one. Said once.
                        yield Assembled::Event(Err(Error::MessageAssembly {
                            message: format!(
                                "input for a call in block {index}, which \
                                 never started: the message is without the \
                                 call"
                            )
                            .into(),
                            delta: Some(Delta::Json { partial_json }),
                        }));
                    }
                }
                // Not input, but for a call, which is acted on: what it adds
                // could be the argument that matters, so the call is no more.
                // Never let it pass for complete.
                Ok(Event::ContentBlockDelta { delta, .. })
                    if call.is_some() || is_dropped =>
                {
                    let unknown = matches!(delta, Delta::Other(_));
                    if unknown {
                        yield Assembled::Unplaced(delta.clone());
                    }
                    if let Some(call) = call.take() {
                        is_dropped = true;
                        yield Assembled::Event(Err(Error::MessageAssembly {
                            message: format!(
                                "a delta that is no input for the call `{}` \
                                 of `{}`: the call is incomplete, and \
                                 dropped",
                                name(&call.id), name(&call.name),
                            )
                            .into(),
                            delta: Some(delta),
                        }));
                    }
                }
                Ok(Event::ContentBlockStop { index, incomplete }) => {
                    if let Some(mut call) = call.take() {
                        if incomplete == Some(true) {
                            let input = std::mem::take(&mut input);
                            if let Some(block) =
                                IncompleteBlock::new(kind.block(call), input)
                            {
                                yield Assembled::Incomplete(block);
                            }
                            continue;
                        }

                        // No deltas means the call arrived complete in
                        // `content_block_start` — a PTC / resumed-turn
                        // `tool_use`, or a zero-argument call. Keep its
                        // input as-is (captured in
                        // `ptc.sse.stream.jsonl`).
                        if !input.is_empty() {
                            call.input = match serde_json::from_str(&input) {
                                Ok(input) if is_loadable(&input) => input,
                                // Without streaming, the reply around it could
                                // not be read either.
                                Ok(_) => {
                                    yield Assembled::Event(Err(Error::MessageAssembly {
                                        message: format!(
                                            "the input of the call `{}` of \
                                             `{}` is nested too deep to be \
                                             saved and loaded again: the call \
                                             is dropped",
                                            name(&call.id), name(&call.name),
                                        )
                                        .into(),
                                        delta: None,
                                    }));
                                    continue;
                                }
                                Err(err) => {
                                    yield Assembled::Event(Err(Error::MessageAssembly {
                                        message: format!(
                                            "Failed to parse JSON: {}",
                                            json_error(&err)
                                        )
                                        .into(),
                                        delta: None,
                                    }));
                                    continue;
                                }
                            };
                        }

                        yield Assembled::Event(Ok(match kind.clone() {
                            CallKind::Client => {
                                Event::ToolUse { tool_use: call }
                            }
                            CallKind::Server => {
                                Event::ServerToolUse { tool_use: call }
                            }
                            CallKind::Mcp(server_name) => {
                                Event::McpToolUse {
                                    tool_use: call,
                                    server_name,
                                }
                            }
                        }));
                    } else if !std::mem::take(&mut is_dropped) {
                        yield Assembled::Event(Ok(
                            Event::ContentBlockStop { index, incomplete }
                        ));
                    }
                }
                // What comes after it, if anything does, is not all there is.
                Err(error @ Error::TooLong { .. }) => {
                    is_dropped |= call.take().is_some();
                    yield Assembled::Event(Err(error));
                }
                // What was lost could be a piece of the open call's input: it
                // goes too, as above.
                Err(error) if is_loss(&error) => {
                    let wait = may_end(&error);
                    yield Assembled::Event(Err(error));
                    if let Some(call) = call.take() {
                        is_dropped = true;
                        let error = Error::MessageAssembly {
                            message: format!(
                                "part of the stream was lost inside the call \
                                 `{}` of `{}`: the call is incomplete, and \
                                 dropped",
                                name(&call.id), name(&call.name),
                            )
                            .into(),
                            delta: None,
                        };
                        if wait {
                            lost = Some(error);
                        } else {
                            yield Assembled::Event(Err(error));
                        }
                    }
                }
                event => yield Assembled::Event(event),
            }
        }
        // A call open at the end never saw its stop reason: dropped.
    }
}

/// Extension trait for our crate [`Event`] [`Stream`]s covering several common
/// use cases such as extracting [`Delta`]s or [`text`] and assembling complete
/// [`Message`]s in place.
///
/// [`text`]: FilterExt::text
/// [`Message`]: response::Message
pub trait FilterExt:
    futures::stream::Stream<Item = Result<Event, Error>> + Sized + Send
{
    /// Filter out everything but [`Event::ContentBlockDelta`]. This can include
    /// text, JSON, and tool use. Errors pass through. On a
    /// [resumed](crate::Prompt::resume) turn that is
    /// [`replayed`](Event::ContentBlockDelta::replayed) output too, unmarked.
    fn deltas(
        self,
    ) -> impl futures::Stream<Item = Result<Delta, Error>> + Send {
        self.filter_map(|result| async move {
            match result {
                Ok(Event::ContentBlockDelta { delta, .. }) => Some(Ok(delta)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            }
        })
    }

    /// Filter out everything but the pieces of the text. Errors pass through,
    /// so collecting fails where the stream does, one that ends early
    /// ([`Error::Unfinished`]) included. Text that belongs to a block
    /// this crate doesn't know (a [`Block::Other`]) is left out, as nothing
    /// says that it is the model's answer: to notice one, use
    /// [`deny_unknown`](Self::deny_unknown) first.
    ///
    /// On a [resumed](crate::Prompt::resume) turn, text the paused response
    /// already returned comes again. To show it once, take the events and skip
    /// those [`replayed`](Event::ContentBlockDelta::replayed).
    fn text(self) -> impl futures::Stream<Item = Result<String, Error>> + Send {
        // Index of the open block, if it is one we don't know.
        let mut unknown: Option<usize> = None;
        self.filter_map(move |result| {
            let piece = match result {
                Ok(Event::ContentBlockStart {
                    index,
                    content_block,
                }) => {
                    unknown = content_block.is_other().then_some(index);
                    None
                }
                Ok(Event::ContentBlockDelta {
                    index,
                    delta: Delta::Text { text },
                    ..
                }) if unknown != Some(index) => Some(Ok(text.into_owned())),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            };
            std::future::ready(piece)
        })
    }

    /// Adds [`Event::Message`] to the stream by assembling a message from the
    /// stream in place. If the stream is allowed to complete, the `message`
    /// supplied will be `None` and the complete message yielded as with
    /// [`with_message`].
    ///
    /// # Note:
    /// - Message is set to `None` at the beginning of the stream.
    /// - Implies [`with_tool_use`], and seats a call a clip leaves open
    ///   (see [`Event::Message`]).
    /// - What this crate doesn't know is kept: a block as a [`Block::Other`]
    ///   with the deltas for it, a delta for a text or a thought in
    ///   [`unknown_deltas`]. One for a tool call is an
    ///   [`Error::MessageAssembly`] too, and the call, whose input can't be
    ///   known, is not in the message; one for any other block is the error,
    ///   and the block stays. All of it makes [`Message::has_unknown`] true. An
    ///   unknown event is not part of the message.
    /// - Nor is a call in whose input a piece of the stream was lost (an
    ///   [`Error::Parse`] or [`Error::Stream`]), or what comes for a block
    ///   whose start was: that is an [`Error::MessageAssembly`] after it, once
    ///   for each block. If the start of the message was lost, all of it is,
    ///   and that is one error too.
    /// - An error that ends the stream is the last: none follows for the block or
    ///   the call it was in.
    ///
    /// [`unknown_deltas`]: response::Message::unknown_deltas
    /// [`Message::has_unknown`]: response::Message::has_unknown
    /// [`with_tool_use`]: FilterExt::with_tool_use
    /// [`with_message`]: FilterExt::with_message
    fn with_message_ip(
        self,
        message: &mut Option<response::Message>,
    ) -> impl futures::Stream<Item = Result<Event, Error>> + Send {
        async_stream::stream! {
            let stream = assemble_tool_uses(self);

            pin_mut!(stream);

            // reset the message if it's not already None.
            *message = None;
            // Index of the open block, if it is one we don't know: then every
            // delta for it is kept in it.
            let mut unknown: Option<usize> = None;
            // Index of the last block that started, the one a delta is for,
            // and of one whose deltas were refused.
            let mut open: Option<usize> = None;
            let mut refused: Option<usize> = None;
            // Whether it was said that the message's own start is missing.
            let mut headless = false;

            while let Some(assembled) = stream.next().await {
                let result = match assembled {
                    Assembled::Event(result) => result,
                    // Seated, not shown: `with_tool_use` never yields it.
                    Assembled::Open(block) => {
                        if let Some(message) = message.as_mut() {
                            message.inner.content.push(block);
                        } else if !std::mem::replace(&mut headless, true) {
                            yield Err(Error::MessageAssembly {
                                message: "Tool use received before message start.".into(),
                                delta: None,
                            });
                        }
                        continue;
                    }
                    // Its error follows, or came with the first.
                    Assembled::Unplaced(delta) => {
                        if let Some(message) = message.as_mut() {
                            message.unknown_deltas.push(delta);
                        }
                        continue;
                    }
                    Assembled::Incomplete(block) => {
                        if let Some(message) = message.as_mut() {
                            message
                                .incomplete_content
                                .get_or_insert_default()
                                .push(block);
                        } else if !std::mem::replace(&mut headless, true) {
                            yield Err(Error::MessageAssembly {
                                message: "Tool use received before message start.".into(),
                                delta: None,
                            });
                        }
                        continue;
                    }
                };

                match &result {
                    // Not for the block it would be added to, if there is
                    // one, as its own start was lost. Said once.
                    Ok(Event::ContentBlockDelta { index, delta, .. })
                        if open != Some(*index) && message.is_some() =>
                    {
                        if refused.replace(*index) != Some(*index) {
                            yield Err(Error::MessageAssembly {
                                message: format!(
                                    "a delta for block {index}, which never \
                                     started: the message is without the \
                                     block"
                                )
                                .into(),
                                delta: Some(delta.clone()),
                            });
                        }
                    }
                    // The most common case is content block delta.
                    Ok(Event::ContentBlockDelta { index, delta, ..}) => {
                        if let Some(message) = message.as_mut() {
                            if let Delta::Other(delta) = delta
                                && unknown != Some(*index)
                            {
                                // The block is known, but not what this adds
                                // to it: kept beside it, and said once.
                                #[cfg(feature = "log")]
                                if message.unknown_deltas.is_empty() {
                                    // Not its type, which could quote the
                                    // credential.
                                    log::warn!(
                                        "unknown content block delta for \
                                         block {index}: the assembled \
                                         message is missing what it adds, \
                                         which is in its `unknown_deltas`"
                                    );
                                }
                                message.unknown_deltas.push(
                                    Delta::Other(delta.clone())
                                );
                                let shown = message
                                    .inner
                                    .content
                                    .last()
                                    .is_none_or(Block::is_only_shown);
                                if !shown {
                                    yield Err(Error::MessageAssembly {
                                        message: "a delta this crate doesn't \
                                            know, for a block that is not \
                                            text or thinking: the block is \
                                            incomplete".into(),
                                        delta: Some(
                                            Delta::Other(delta.clone())
                                        ),
                                    });
                                }
                            } else if let Err(e) = message.inner.content.push_delta(delta.clone()) {
                                yield Err(e.into());
                            }
                        } else if !std::mem::replace(&mut headless, true) {
                            yield Err(Error::MessageAssembly {
                                message: "Content block delta received before message start.".into(),
                                delta: Some(delta.clone()),
                            });
                        }
                    }
                    Ok(Event::MessageStart { message: start }) => {
                        *message = Some(start.clone());
                        headless = false;
                        // It counts its blocks from 0 again.
                        (open, refused) = (None, None);
                    }
                    Ok(Event::ContentBlockStart {
                        index, content_block,
                    }) => {
                        unknown = content_block.is_other().then_some(*index);
                        open = Some(*index);
                        if let Some(message) = message.as_mut() {
                            // As without streaming: the message is the
                            // last model's, and the block another one was
                            // cut off in is gone.
                            if let Block::Fallback { to, .. } = content_block {
                                message.model = to.model.clone();
                                if let Some(incomplete) =
                                    &mut message.incomplete_content
                                {
                                    incomplete.clear();
                                }
                            }
                            message.inner.content.push(
                                content_block.clone()
                            );
                        } else if !std::mem::replace(&mut headless, true) {
                            yield Err(Error::MessageAssembly {
                                message: "Content block received before message start.".into(),
                                delta: None,
                            });
                        }
                    }
                    Ok(Event::ToolUse { tool_use }) => {
                        if let Some(message) = message.as_mut() {
                            message.inner.content.push(tool_use.clone());
                        } else if !std::mem::replace(&mut headless, true) {
                            yield Err(Error::MessageAssembly {
                                message: "Tool use received before message start.".into(),
                                delta: None,
                            });
                        }
                    }
                    Ok(Event::ServerToolUse { tool_use }) => {
                        if let Some(message) = message.as_mut() {
                            // No `From<tool::Use>` shortcut here: that builds a
                            // `Block::ToolUse`. A server tool use is its own
                            // block.
                            message.inner.content.push(
                                crate::prompt::message::Block::ServerToolUse {
                                    call: tool_use.clone(),
                                },
                            );
                        } else if !std::mem::replace(&mut headless, true) {
                            yield Err(Error::MessageAssembly {
                                message: "Server tool use received before message start.".into(),
                                delta: None,
                            });
                        }
                    }
                    Ok(Event::McpToolUse { tool_use, server_name }) => {
                        if let Some(message) = message.as_mut() {
                            message.inner.content.push(Block::McpToolUse {
                                call: tool_use.clone(),
                                server_name: server_name.clone(),
                            });
                        } else if !std::mem::replace(&mut headless, true) {
                            yield Err(Error::MessageAssembly {
                                message: "MCP tool use received before message start.".into(),
                                delta: None,
                            });
                        }
                    }
                    Ok(Event::MessageDelta {
                        delta,
                        usage,
                        context_management,
                        input_transformations,
                    }) => {
                        if let Some(message) = message.as_mut() {
                            message.apply_delta(delta.clone());
                            if let Some(entries) = input_transformations {
                                message.input_transformations =
                                    Some(entries.clone());
                            }
                            if let Some(usage) = usage {
                                message.usage.apply_delta(usage.clone());
                            }
                            if context_management.is_some() {
                                message.context_management =
                                    context_management.clone();
                            }
                        } else if !std::mem::replace(&mut headless, true) {
                            yield Err(Error::MessageAssembly {
                                message: "Message delta received before message start.".into(),
                                delta: None,
                            });
                        }
                    }
                    Ok(Event::MessageStop) => {
                        if let Some(message) = message.take() {
                            yield Ok(Event::Message { message });
                        } else if !std::mem::take(&mut headless) {
                            yield Err(Error::MessageAssembly {
                                message: "Message stop received before message start.".into(),
                                delta: None,
                            });
                        }
                    }
                    Ok(Event::ContentBlockStop {
                        index, incomplete: Some(true),
                    }) if open == Some(*index) => {
                        if let Some(message) = message.as_mut() {
                            let block = message
                                .inner
                                .content
                                .pop()
                                .and_then(|block| IncompleteBlock::new(
                                    block,
                                    String::new(),
                                ));
                            message
                                .incomplete_content
                                .get_or_insert_default()
                                .extend(block);
                        }
                    }
                    Ok(Event::ContentBlockStop { .. })
                    | Ok(Event::Ping)
                    // Not a part of the message, as far as can be told.
                    | Ok(Event::Other(_))
                    | Ok(Event::JsonObject { .. })
                    | Ok(Event::Message { .. })=> {
                        // This is a no-op. We don't need to do anything with
                        // this event.
                    }
                    Err(_) => {
                        // It's passed through below.
                    }
                }


                yield result;
            }
        }
    }

    /// Adds [`Event::Message`] to the stream by assembling a message from
    /// the stream. If you need to interrupt the stream and take the partially
    /// assembled message with you, use [`Self::with_message_ip`].
    fn with_message(
        self,
    ) -> impl futures::Stream<Item = Result<Event, Error>> + Send {
        async_stream::stream! {
            let mut message = None;

            let stream = self.with_message_ip(&mut message);

            pin_mut!(stream);

            while let Some(result) = stream.next().await {
                yield result;
            }
        }
    }

    /// Yields tool_use events when complete, instead of an empty tool use at
    /// the beginning and then having to handle the deltas yourself when a tool
    /// call is 99% of the time only useful when complete. This will also skip
    /// `input_json_delta` events, but for those of a [`Block::Other`], and the
    /// call's [`ContentBlockStop`], whose place its event takes.
    ///
    /// # Note
    /// A call is yielded when its block closes, *before* the
    /// [`MessageDelta`] carrying the turn's [`StopReason`]. For display only:
    /// a [`Refusal`], [`StopSequence`] or [`MaxTokens`] stop can still
    /// follow, and such a call must not run — a stop sequence matched inside
    /// a string argument closes the block, the argument cut at the match. A
    /// clip at `max_tokens` streams a call's input only through its last
    /// completed argument and never closes the block: such a call is never
    /// yielded here, and never errors ([`with_message`] seats it, closed).
    /// Nor is one yielded that got a delta this crate doesn't know: that is
    /// an [`Error::MessageAssembly`] in its place. Nor one with a piece of
    /// its input lost to an [`Error::Parse`] or [`Error::Stream`], which the
    /// same error follows. One a [resumable](crate::Prompt::resumable) response
    /// stopped inside is not yielded either.
    /// To dispatch, use [`with_message`] and take
    /// [`response::Message::tool_uses`] from the final [`Event::Message`].
    ///
    /// [`ContentBlockStop`]: Event::ContentBlockStop
    /// [`Refusal`]: StopReason::Refusal
    /// [`StopSequence`]: StopReason::StopSequence
    /// [`MaxTokens`]: StopReason::MaxTokens
    /// [`with_message`]: FilterExt::with_message
    fn with_tool_use(
        self,
    ) -> impl futures::Stream<Item = Result<Event, Error>> + Send {
        assemble_tool_uses(self).filter_map(|assembled| async move {
            match assembled {
                Assembled::Event(result) => Some(result),
                Assembled::Open(_)
                | Assembled::Incomplete(_)
                | Assembled::Unplaced(_) => None,
            }
        })
    }

    /// Stop at the first thing in the stream this crate would keep without
    /// understanding: it becomes an [`Error::Unknown`] that names its `type`,
    /// and nothing follows it. Without this, they are ordinary items. That is
    ///
    /// - an [`Event::Other`] or a [`Delta::Other`];
    /// - a citation this crate doesn't model, in its delta;
    /// - the start of a block that [`has_unknown`] things: a [`Block::Other`],
    ///   a server tool's result with unmodeled content, a call by an unknown
    ///   caller;
    /// - a `message_delta` with a [`StopReason::Other`];
    /// - a message, at the start of the stream or assembled, that
    ///   [`has_unknown`](response::Message::has_unknown) things. What isn't
    ///   covered there isn't here.
    ///
    /// Put it *before* [`with_message`], which then never yields a message
    /// with something missing.
    ///
    /// ```rust
    /// # use misanthropic::stream::{Error, FilterExt, Stream};
    /// use futures::TryStreamExt;
    ///
    /// # futures::executor::block_on(async {
    /// let stream = Stream::replay(r#"{"type":"made_up_event"}"#);
    /// let items: Result<Vec<_>, _> =
    ///     stream.deny_unknown().with_message().try_collect().await;
    /// let Err(Error::Unknown { error }) = items else { panic!() };
    /// assert_eq!(error.kind(), "made_up_event");
    /// # })
    /// ```
    ///
    /// [`has_unknown`]: Block::has_unknown
    /// [`with_message`]: FilterExt::with_message
    fn deny_unknown(
        self,
    ) -> impl futures::Stream<Item = Result<Event, Error>> + Send {
        async_stream::stream! {
            let stream = self;
            pin_mut!(stream);

            while let Some(result) = stream.next().await {
                if let Some(error) = result.as_ref().ok().and_then(Event::unknown) {
                    yield Err(error.shown().into());
                    // Not to go on: a block's deltas would follow without the
                    // block, and end up in the one before it.
                    return;
                }
                yield result;
            }
        }
    }

    /// Adds [`Event::JsonObject`] to the stream by incrementally scanning
    /// [`Text`] and tool-input JSON for completed elements of the outermost
    /// array (the [`Items`] shape). Elements are yielded the moment their
    /// closing byte arrives — before the block, let alone the message,
    /// completes. A number or a literal has none, and waits for the comma or
    /// bracket after it. All original events still pass through.
    ///
    /// # Note:
    /// - Text blocks are scanned unconditionally — call this when
    ///   [`output_config`] is set (the block is then guaranteed to be JSON).
    /// - Apply *upstream* of [`with_tool_use`] / [`with_message`], which
    ///   consume the input JSON deltas this scans.
    /// - A call can come whole in its [`ContentBlockStart`], without deltas:
    ///   its elements are yielded when it closes.
    /// - A block that ends mid-value (e.g. on [`MaxTokens`]) yields
    ///   [`Error::JsonAssembly`], and so does a call cut off there, which the
    ///   API never closes.
    /// - Where a piece of a block is lost (an [`Error::Parse`] or
    ///   [`Error::Stream`]) and the stream goes on, the same error follows, and
    ///   the rest of the block is not scanned. Nor is a block whose start was
    ///   lost.
    /// - An error that says why the stream ended (an [`Error::Anthropic`],
    ///   [`Error::Stream`], [`Error::TooLong`] or [`Error::Unfinished`]) is
    ///   the last: none follows for the block it was in.
    /// - Each block is scanned from its own start: when a model declines
    ///   partway, the one after the [`Fallback`] begins the array again. Drop
    ///   the elements of an earlier [`index`] then.
    ///
    /// [`ContentBlockStart`]: Event::ContentBlockStart
    /// [`Text`]: Block::Text
    /// [`Items`]: crate::prompt::Items
    /// [`output_config`]: crate::Prompt::output_config
    /// [`with_tool_use`]: FilterExt::with_tool_use
    /// [`with_message`]: FilterExt::with_message
    /// [`MaxTokens`]: StopReason::MaxTokens
    /// [`Fallback`]: Block::Fallback
    /// [`index`]: Event::JsonObject::index
    fn with_json(
        self,
    ) -> impl futures::Stream<Item = Result<Event, Error>> + Send {
        async_stream::stream! {
            let stream = self;
            pin_mut!(stream);

            // The in-progress block.
            let mut scan: Option<BlockScan> = None;
            // Whether the last item says why the stream ended, if it did.
            let mut ended = false;
            // Index of the last block that started, and of one that never did.
            let mut open: Option<usize> = None;
            let mut refused: Option<usize> = None;
            // That a block is not scanned on, for an error that [`may_end`] the
            // stream: held back until it goes on.
            let mut broken: Option<Error> = None;

            while let Some(result) = stream.next().await {
                if let Some(error) = broken
                    .take_if(|_| !result.as_ref().is_err_and(explains_end))
                {
                    yield Err(error);
                }

                // A call cut off at `max_tokens` is never closed: the turn
                // just moves on.
                if let Ok(
                    Event::ContentBlockStart { .. }
                    | Event::MessageDelta { .. }
                    | Event::MessageStop,
                ) = &result
                    && let Some(scan) = scan.take()
                {
                    for item in scan.end(false) {
                        yield item;
                    }
                }

                match &result {
                    Ok(Event::MessageStart { .. }) => {
                        (open, refused) = (None, None);
                    }
                    Ok(Event::ContentBlockStart { index, content_block }) => {
                        open = Some(*index);
                        scan = match content_block {
                            Block::Text { .. } => Some(BlockScan {
                                index: *index,
                                scanner: ArrayScanner::default(),
                                input: None,
                            }),
                            Block::ToolUse { call }
                            | Block::ServerToolUse { call }
                            | Block::McpToolUse { call, .. } => {
                                // `{}` is a call whose input is to come.
                                let given = call
                                    .input
                                    .as_object()
                                    .is_none_or(|input| !input.is_empty());
                                Some(BlockScan {
                                    index: *index,
                                    scanner: ArrayScanner::default(),
                                    input: given
                                        .then(|| call.input.to_string()),
                                })
                            }
                            _ => None,
                        };
                    }
                    Ok(Event::ContentBlockDelta { index, delta, .. }) => {
                        let chunk = match delta {
                            Delta::Text { text } => Some(text.as_ref()),
                            Delta::Json { partial_json } => {
                                Some(partial_json.as_ref())
                            }
                            _ => None,
                        };
                        if let Some(chunk) = chunk
                            && let Some(scan) = scan
                                .as_mut()
                                .filter(|scan| scan.index == *index)
                        {
                            for item in scan.feed(chunk) {
                                yield item;
                            }
                        } else if chunk.is_some()
                            && open != Some(*index)
                            && refused.replace(*index) != Some(*index)
                        {
                            yield Err(Error::JsonAssembly {
                                message: "the block's start was lost: it is \
                                    not scanned".into(),
                                index: *index,
                            });
                        }
                    }
                    Ok(Event::ContentBlockStop { index, incomplete }) => {
                        let closed = *incomplete != Some(true);
                        if let Some(scan) =
                            scan.take_if(|scan| scan.index == *index)
                        {
                            for item in scan.end(closed) {
                                yield item;
                            }
                        }
                    }
                    _ => {}
                }

                ended = result.as_ref().is_err_and(explains_end);
                // Of which nothing more can be read, if anything comes.
                if matches!(result, Err(Error::TooLong { .. })) {
                    scan = None;
                }
                let lost = result.as_ref().is_err_and(is_loss);
                let wait = result.as_ref().is_err_and(may_end);
                yield result;

                // What was lost could be a piece of the JSON.
                if lost && let Some(scan) = scan.take() {
                    let error = Error::JsonAssembly {
                        message: "part of the stream was lost inside the \
                            block: the rest of it is not scanned".into(),
                        index: scan.index,
                    };
                    if wait {
                        broken = Some(error);
                    } else {
                        yield Err(error);
                    }
                }
            }

            // The stream ended inside the block, and nothing else says so.
            for item in scan
                .filter(|_| !ended)
                .into_iter()
                .flat_map(|scan| scan.end(false))
            {
                yield item;
            }
        }
    }

    /// [`with_json`], typed: yields each completed element of the outermost
    /// array deserialized as a `T`, dropping all other events (errors still
    /// pass through). Pair with a [`Prompt::structured_output`] of
    /// [`Items<T>`] so every element is guaranteed by the schema to be a
    /// `T`.
    ///
    /// With [`fallbacks`], elements can repeat after an
    /// [`Error::JsonAssembly`], and nothing here says from where: use
    /// [`with_json`], whose events have an index, or the assembled message's
    /// [`json`].
    ///
    /// [`fallbacks`]: crate::Prompt::fallbacks
    /// [`json`]: response::Message::json
    /// [`with_json`]: FilterExt::with_json
    /// [`Prompt::structured_output`]: crate::Prompt::structured_output
    /// [`Items<T>`]: crate::prompt::Items
    fn json_items<T>(
        self,
    ) -> impl futures::Stream<Item = Result<T, Error>> + Send
    where
        T: serde::de::DeserializeOwned + Send,
    {
        self.with_json().filter_map(|result| async move {
            match result {
                Ok(Event::JsonObject { index, value }) => {
                    Some(serde_json::from_value(value).map_err(|error| {
                        Error::JsonAssembly {
                            message: format!(
                                "Element does not deserialize: {}",
                                json_error(&error)
                            )
                            .into(),
                            index,
                        }
                    }))
                }
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            }
        })
    }
}

impl<S> FilterExt for S where
    S: futures::Stream<Item = Result<Event, Error>> + Send
{
}

#[cfg(test)]
pub(crate) mod tests {
    /// The serialized shapes, pinned to literal JSON so a change to them is
    /// a deliberate edit here.
    #[test]
    fn error_serializes_to_tagged_shapes() {
        let shape = |err: Error| serde_json::to_value(err).unwrap();
        let literal = |json: &str| {
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        };
        let event = || sse::Event {
            event: "error".into(),
            data: "{".into(),
            id: "7".into(),
            retry: None,
        };

        let error = serde_json::from_str::<u8>("{").unwrap_err();
        let message = format!("JSON error: {error}");
        assert_eq!(
            shape(Error::Parse {
                error,
                event: event()
            }),
            literal(&format!(
                r#"{{"type":"parse","message":"{message}",
                    "event":{{"event":"error","data":"{{","id":"7","retry":null}}}}"#
            ))
        );

        assert_eq!(
            shape(Error::Anthropic {
                error: AnthropicError::Overloaded {
                    message: "busy".into(),
                    info: Default::default()
                },
                event: event(),
            }),
            literal(
                r#"{"type":"anthropic","message":"API error: overloaded (529): busy",
                    "error":{"type":"overloaded_error","message":"busy"},
                    "event":{"event":"error","data":"{","id":"7","retry":null}}"#
            )
        );

        assert_eq!(
            shape(Error::MessageAssembly {
                message: "no start".into(),
                delta: None,
            }),
            literal(
                r#"{"type":"message_assembly",
                    "message":"Message assembly error: no start","delta":null}"#
            )
        );

        let delta = Delta::Text { text: "x".into() };
        let mismatch = DeltaError::ContentMismatch {
            error: ContentMismatch {
                from: delta,
                to: "Block::Thought",
            },
        };
        let message = Error::from(DeltaError::Parse {
            error: String::new(),
        })
        .to_string();
        assert!(message.starts_with("Delta error"));
        assert_eq!(
            shape(mismatch.into())["error"],
            literal(
                r#"{"ContentMismatch":{"error":{
                    "from":"Delta::Text","to":"Block::Thought"}}}"#
            )
        );

        assert_eq!(
            shape(Error::JsonAssembly {
                message: "cut off".into(),
                index: 2,
            }),
            literal(
                r#"{"type":"json_assembly",
                    "message":"JSON assembly error: cut off","index":2}"#
            )
        );

        assert_eq!(
            shape(Error::Unfinished),
            literal(
                r#"{"type":"unfinished",
                    "message":"The stream ended before `message_stop`: the message is cut short"}"#
            )
        );

        let long = sse::Parser::with_limit(3).push(b"data");
        assert_eq!(
            shape(long.into_iter().find_map(Result::err).unwrap().into()),
            literal(
                r#"{"type":"too_long",
                    "message":"a server-sent event is longer than the limit of 3 bytes, which `Client::buffer_limit` sets",
                    "limit":3}"#
            )
        );
    }

    use futures::TryStreamExt;

    #[allow(unused_imports)] // because conditional compilation.
    use crate::{
        Id, Prompt,
        prompt::{Message, message::Role},
    };

    use super::*;

    // Actual JSON from the API.

    pub const CONTENT_BLOCK_START: &str = "{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"} }";
    pub const CONTENT_BLOCK_DELTA: &str = "{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Certainly! I\"}     }";

    // Test each event individually.
    #[test]
    pub fn test_event_ping() {
        let event: Event = serde_json::from_str(r#"{"type":"ping"}"#).unwrap();
        match event {
            Event::Ping => {}
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    #[test]
    pub fn test_event_message_start() {
        let event: Event = serde_json::from_str(
            r#"{"type":"message_start","message":{"id":"msg_014p7gG3wDgGV9EUtLvnow3U","type":"message","role":"assistant","model":"claude-3-haiku-20240307","stop_sequence":null,"usage":{"input_tokens":472,"output_tokens":2},"content":[],"stop_reason":null}}"#,
        )
        .unwrap();
        match event {
            Event::MessageStart { message } => {
                assert_eq!(Role::from(message.inner.role), Role::Assistant);
                assert_eq!(message.id, "msg_014p7gG3wDgGV9EUtLvnow3U");
            }
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    #[test]
    pub fn test_event_content_block_start() {
        // Test tool_use delta. Text is tested in many other places.
        let event: Event = serde_json::from_str(r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_01T1x1fJ34qAmk2tNTrN7Up6","name":"get_weather","input":{}}}"#).unwrap();
        match event {
            Event::ContentBlockStart {
                index,
                content_block,
            } => {
                assert_eq!(index, 1);
                assert!(content_block.is_tool_use());
            }
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    #[test]
    pub fn test_event_content_block_delta() {
        // text delta
        let event: Event = serde_json::from_str(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" check"}}"#,
        )
        .unwrap();
        match event {
            Event::ContentBlockDelta { index, delta, .. } => {
                assert_eq!(index, 0);
                assert_eq!(
                    delta,
                    Delta::Text {
                        text: " check".into()
                    }
                );
            }
            _ => panic!("Unexpected event: {:?}", event),
        }
        // json delta
        let event: Event = serde_json::from_str(
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":" Francisc"}}"#,
        )
        .unwrap();
        match event {
            Event::ContentBlockDelta { index, delta, .. } => {
                assert_eq!(index, 1);
                assert_eq!(
                    delta,
                    Delta::Json {
                        partial_json: " Francisc".into()
                    }
                );
            }
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    #[test]
    pub fn test_event_content_block_stop() {
        let event: Event =
            serde_json::from_str(r#"{"type":"content_block_stop","index":0}"#)
                .unwrap();
        match event {
            Event::ContentBlockStop { index, .. } => {
                assert_eq!(index, 0);
            }
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    #[test]
    pub fn test_event_message_delta() {
        let event: Event = serde_json::from_str(
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":89}}"#,
        )
        .unwrap();
        match event {
            Event::MessageDelta { delta, usage, .. } => {
                assert!(
                    delta
                        .stop_reason
                        .is_some_and(|reason| reason.is_tool_use())
                );
                assert!(delta.stop_sequence.is_none());
                assert_eq!(usage.unwrap().output_tokens, 89);
            }
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    #[test]
    pub fn test_event_message_stop() {
        let event: Event =
            serde_json::from_str(r#"{"type":"message_stop"}"#).unwrap();
        match event {
            Event::MessageStop => {}
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    // MessageDelta tests.

    #[test]
    pub fn test_message_delta() {
        let delta: MessageDelta = serde_json::from_str(
            r#"{"stop_reason":"tool_use","stop_sequence":null}"#,
        )
        .unwrap();
        assert!(delta.stop_reason.is_some_and(|reason| reason.is_tool_use()));
        assert!(delta.stop_sequence.is_none());
    }

    /// Creates a mock stream from a string (likely `include_str!`). The string
    /// should be a series of `event`, `data`, and empty lines (a SSE stream).
    /// Anthropic provides such example data in the API documentation.
    pub fn mock_stream(text: &'static str) -> Stream {
        use itertools::Itertools;

        // TODO: one of every possible variants, even if it doesn't make sense.
        let inner = futures::stream::iter(
            // first line should be `event`, second line should be `data`, third
            // line should be empty.
            text.lines().tuples().map(|(event, data, _empty)| {
                assert!(_empty.is_empty());

                Ok(sse::Event {
                    event: event.strip_prefix("event: ").unwrap().into(),
                    data: data.strip_prefix("data: ").unwrap().into(),
                    id: "".into(),
                    retry: None,
                })
            }),
        );

        Stream::new(inner)
    }

    /// A raw SSE fixture's `data:` payloads in the wrapped jsonl format — the
    /// same pure text transform as `test/data/capture.sh` — so
    /// [`roundtrip_sse`](crate::utils::roundtrip_sse) can gate it per event.
    pub(crate) fn sse_jsonl(sse: &str) -> String {
        sse.lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|payload| match payload.starts_with(r#"{"type":"error""#) {
                true => format!("{{\"Err\":{payload}}}\n"),
                false => format!("{{\"Ok\":{payload}}}\n"),
            })
            .collect()
    }

    /// Replay a wrapped `*.sse.stream.jsonl` fixture — one
    /// `{"Ok": <event>}` / `{"Err": <error event>}` per line (see
    /// `test/data/README.md`) — as a stream. `Err` lines surface as the real
    /// typed [`Error::Anthropic`], exactly as the live stream would, so error
    /// frames get parse coverage rather than a placeholder.
    #[allow(clippy::result_large_err)] // see `Stream::new`: `Event` dominates.
    pub fn mock_stream_jsonl(
        text: &'static str,
    ) -> impl futures::Stream<Item = Result<Event, Error>> + Send {
        futures::stream::iter(text.lines().map(|line| {
            let res: Result<Event, ErrorEvent> =
                serde_json::from_str(line).unwrap();
            match res {
                Ok(event) => Ok(event),
                Err(error_event) => {
                    let data = serde_json::to_string(&error_event).unwrap();
                    Err(Error::Anthropic {
                        error: error_event.into(),
                        event: sse::Event {
                            event: "error".into(),
                            data,
                            id: "".into(),
                            retry: None,
                        },
                    })
                }
            }
        }))
    }

    /// A capture of 2026-12-23: every event round-trips and the turn
    /// assembles.
    fn controls_turn(fixture: &'static str) -> response::Message {
        crate::utils::roundtrip_sse(fixture).assert_round_trips();
        assembled(fixture)
    }

    /// `display: "titles"` (Haiku 4.5): each title is one `thinking_delta`
    /// ending in a newline, among empty ones, and the block is signed.
    #[test]
    fn thinking_titles_assemble() {
        let turn = controls_turn(include_str!(
            "../test/data/controls/thinking_titles.sse.stream.jsonl"
        ));
        let [Block::Thought { thought, signature }, Block::Text { .. }] =
            &turn.inner.content[..]
        else {
            panic!("a thought, then text: {:?}", turn.inner.content);
        };
        let titles: Vec<_> = thought.lines().collect();
        assert_eq!(
            titles,
            [
                "Labeling the three boxes.",
                "Weighing the three boxes against the gold coin.",
                "Working through the probabilities.",
            ]
        );
        assert!(!signature.is_empty());

        // Not streamed, the same request gets no titles.
        let twin: response::Message = crate::utils::roundtrip(include_str!(
            "../test/data/controls/thinking_titles.response.json"
        ));
        let thoughts: Vec<_> = twin.inner.content.thoughts().collect();
        assert_eq!(thoughts.len(), 1);
        assert_eq!(thoughts[0].text(), Some(""));
    }

    /// With `thinking-token-count-2026-05-13` (Haiku 4.5, `omitted`): each
    /// `thinking_delta` has an estimate or `null`, on top of the last.
    #[test]
    fn thinking_token_estimates_add_up() {
        const FIXTURE: &str = include_str!(
            "../test/data/controls/thinking_tokens.sse.stream.jsonl"
        );
        let turn = controls_turn(FIXTURE);
        let real = turn.usage.output_tokens_details.unwrap().thinking_tokens;
        assert_eq!(real, 719);

        let deltas: Vec<Delta> = futures::executor::block_on(
            mock_stream_jsonl(FIXTURE).deltas().try_collect(),
        )
        .unwrap();
        let estimates: Vec<_> =
            deltas.iter().filter_map(Delta::estimated_tokens).collect();
        assert_eq!(estimates, [50, 200, 200, 150]);
        // Merged, they are one estimate, which the signature leaves alone.
        let thought = deltas
            .into_iter()
            .take_while(|delta| !matches!(delta, Delta::Text { .. }))
            .reduce(|a, b| a.merge(b).unwrap())
            .unwrap();
        assert_eq!(thought.estimated_tokens(), Some(600));
        assert!(thought.thought_complete());
    }

    /// The docs: an estimate can come for a redacted block, which has no text
    /// for it to be added to.
    #[test]
    fn an_estimate_leaves_a_redacted_thought_alone() {
        let redacted = Block::RedactedThought {
            signature: "abc".into(),
        };
        let delta: Delta = serde_json::from_str(
            r#"{"type":"thinking_delta","thinking":"","estimated_tokens":50}"#,
        )
        .unwrap();
        let mut block = redacted.clone();
        block.merge_deltas([delta]).unwrap();
        assert_eq!(block, redacted);
        // Text would be lost, so that is still refused.
        assert!(block.merge_deltas([Delta::thought("Hm.")]).is_err());
    }

    /// `display: "updates"` (Opus 5.6): the reasoning block is empty, and the
    /// note before the call is a signed thinking block of its own, with text.
    #[test]
    fn thinking_updates_assemble() {
        let turn = controls_turn(include_str!(
            "../test/data/controls/thinking_updates.sse.stream.jsonl"
        ));
        let [
            Block::Thought {
                thought: reasoning, ..
            },
            Block::Thought {
                thought: update,
                signature,
            },
            Block::ToolUse { .. },
        ] = &turn.inner.content[..]
        else {
            panic!("two thoughts, then a call: {:?}", turn.inner.content);
        };
        assert!(reasoning.is_empty());
        assert!(update.starts_with("`auth.py` only imports `retry`"));
        assert!(!signature.is_empty());
    }

    /// `input_transformations` comes in `message_start`; a `message_delta`
    /// that carries one (another model took over; from the docs, not
    /// captured) replaces it.
    #[test]
    fn input_transformations_assemble() {
        use crate::response::BindingMismatch;

        let fixture = include_str!(
            "../test/data/controls/binding_dropped.sse.stream.jsonl"
        );
        let reasons = |turn: response::Message| -> Vec<BindingMismatch> {
            let entries = turn.input_transformations.unwrap();
            entries.iter().filter_map(|e| e.reason().cloned()).collect()
        };
        assert_eq!(reasons(controls_turn(fixture)), [BindingMismatch::Prefix]);

        let replaced = fixture.replace(
            r#"{"Ok":{"type":"message_delta","#,
            r#"{"Ok":{"type":"message_delta","input_transformations":[{"type":"thinking_dropped","path":"messages.1.content.0","reason":"model_binding_mismatch"}],"#,
        );
        assert_eq!(
            reasons(controls_turn(replaced.leak())),
            [BindingMismatch::Model]
        );
    }

    /// Assemble a captured SSE fixture (see [`mock_stream_jsonl`]) into its
    /// response, as a streaming client would.
    pub(crate) fn assembled(jsonl: &'static str) -> crate::response::Message {
        assembled_from(mock_stream_jsonl(jsonl))
    }

    /// [`assembled`], from a raw SSE fixture (see [`mock_stream`]).
    pub(crate) fn assembled_sse(sse: &'static str) -> crate::response::Message {
        assembled_from(mock_stream(sse))
    }

    /// The last [`Event::Message`] `events` assemble into.
    fn assembled_from(
        events: impl futures::Stream<Item = Result<Event, Error>> + Send,
    ) -> crate::response::Message {
        use futures::StreamExt;

        let events = events.with_message();
        futures::executor::block_on(
            events
                .filter_map(async |event| match event {
                    Ok(Event::Message { message }) => Some(message),
                    _ => None,
                })
                .collect::<Vec<_>>(),
        )
        .pop()
        .expect("the fixture assembles a message")
    }

    /// An SSE `error` event arrives after the HTTP 200, so there is no
    /// status to take: an unrecognized `type` mid-stream stays
    /// `Other { code: None }`, while known types keep their implied one.
    #[tokio::test]
    async fn test_mid_stream_error_has_no_http_status() {
        use futures::StreamExt;

        const SSE: &str = "event: error\n\
            data: {\"type\":\"error\",\"error\":{\"type\":\"unknown\",\"message\":\"resample\"}}\n\
            \n\
            event: error\n\
            data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\
            \n";

        let errors: Vec<_> = mock_stream(SSE)
            .map(|r| match r {
                Err(Error::Anthropic { error, .. }) => error,
                other => panic!("expected Error::Anthropic, got {other:?}"),
            })
            .collect()
            .await;

        assert_eq!(errors[0], AnthropicError::new("unknown", "resample"));
        assert_eq!(errors[0].status(), None);
        assert_eq!(errors[1].status(), std::num::NonZeroU16::new(529));
    }

    /// A clonable sink so the bytes survive `record` consuming it.
    #[derive(Clone, Default)]
    struct SharedBuf(std::sync::Arc<std::sync::Mutex<(Vec<u8>, bool)>>);
    impl futures::io::AsyncWrite for SharedBuf {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut std::task::Context,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.0.lock().unwrap().0.extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut std::task::Context,
        ) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut std::task::Context,
        ) -> Poll<std::io::Result<()>> {
            self.0.lock().unwrap().1 = true;
            Poll::Ready(Ok(()))
        }
    }

    /// `record(replay(fixture))` reproduces the file byte-for-byte: the
    /// recorder's wrapper concatenation is the exact inverse of `replay`'s
    /// unwrap slicing, both pure text — no trip through the crate's own
    /// types in either direction. Covers both halves of the round trip.
    #[test]
    fn test_record_reproduces_fixture() {
        use futures::StreamExt;

        const FIXTURE: &str = include_str!(
            "../test/data/system_after_server_tool.sse.stream.jsonl"
        );

        let sink = SharedBuf::default();
        let stream = Stream::replay(FIXTURE).record(sink.clone());

        let n = futures::executor::block_on(
            stream.fold(0usize, |n, _| async move { n + 1 }),
        );
        assert_eq!(n, FIXTURE.lines().count());

        let (bytes, closed) = {
            let guard = sink.0.lock().unwrap();
            (guard.0.clone(), guard.1)
        };
        assert!(closed, "the writer must be closed at end of stream");
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), FIXTURE);
    }

    #[test]
    fn test_content_block_start() {
        let event: Event = serde_json::from_str(CONTENT_BLOCK_START).unwrap();
        match event {
            Event::ContentBlockStart {
                index,
                content_block,
            } => {
                assert_eq!(index, 0);
                if let Block::Text {
                    text,
                    cache_control,
                    ..
                } = content_block
                {
                    assert_eq!(text.as_ref(), "");
                    assert!(cache_control.is_none());
                } else {
                    panic!("Unexpected content block: {:?}", content_block);
                }
            }
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    #[test]
    fn test_content_block_delta() {
        let event: Event = serde_json::from_str(CONTENT_BLOCK_DELTA).unwrap();
        match event {
            Event::ContentBlockDelta { index, delta, .. } => {
                assert_eq!(index, 0);
                assert_eq!(
                    delta,
                    Delta::Text {
                        text: "Certainly! I".into()
                    }
                );
            }
            _ => panic!("Unexpected event: {:?}", event),
        }
    }

    #[test]
    fn test_content_block_delta_merge() {
        // Merge text deltas.
        let text_delta = Delta::Text {
            text: "Certainly! I".into(),
        }
        .merge(Delta::Text {
            text: " can".into(),
        })
        .unwrap()
        .merge(Delta::Text { text: " do".into() })
        .unwrap();

        assert_eq!(
            text_delta,
            Delta::Text {
                text: "Certainly! I can do".into()
            }
        );

        // Merge JSON deltas.
        let json_delta = Delta::Json {
            partial_json: r#"{"key":"#.into(),
        }
        .merge(Delta::Json {
            partial_json: r#""value"}"#.into(),
        })
        .unwrap();

        assert_eq!(
            json_delta,
            Delta::Json {
                partial_json: r#"{"key":"value"}"#.into()
            }
        );

        // Content mismatch.
        let mismatch = json_delta.merge(text_delta).unwrap_err();

        assert_eq!(
            mismatch.to_string(),
            ContentMismatch {
                from: Delta::Text {
                    text: "Certainly! I can do".into()
                },
                to: "Delta::Json"
            }
            .to_string()
        );

        // Other way around, for coverage.
        let text_delta = Delta::Text {
            text: "Certainly!".into(),
        };
        let json_delta = Delta::Json {
            partial_json: r#"{"key":"value"}"#.into(),
        };

        let mismatch = text_delta.merge(json_delta).unwrap_err();

        assert_eq!(
            mismatch.to_string(),
            ContentMismatch {
                from: Delta::Json {
                    partial_json: r#"{"key":"value"}"#.into()
                },
                to: "Delta::Text"
            }
            .to_string()
        );
    }

    // ArrayScanner unit tests. Chunk splits mirror the wire: the captures in
    // `test/data/incremental/` split mid-token, so feeds here split at the
    // nastiest spots (mid-escape, mid-number) on purpose.

    /// The elements a chunk completes, all of which parse.
    fn fed(scanner: &mut ArrayScanner, chunk: &str) -> Vec<serde_json::Value> {
        scanner
            .feed(chunk)
            .into_iter()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn test_array_scanner_split_mid_escape() {
        let mut scanner = ArrayScanner::default();
        // First chunk ends on a pending escape inside a string element.
        let out = fed(&mut scanner, r#"["a\"#);
        assert!(out.is_empty());
        let out = fed(&mut scanner, r#""x", 42"#);
        assert_eq!(out, vec![serde_json::json!("a\"x")]);
        let out = fed(&mut scanner, r#"]"#);
        assert_eq!(out, vec![serde_json::json!(42)]);
        assert!(!scanner.is_truncated());
    }

    #[test]
    fn test_array_scanner_nested_containers() {
        let mut scanner = ArrayScanner::default();
        // Elements that are themselves arrays and objects; trailing root
        // fields after the target array are ignored.
        let out = fed(&mut scanner, r#"{"items":[[1,2],{"a":[3]}],"x":1}"#);
        assert_eq!(
            out,
            vec![serde_json::json!([1, 2]), serde_json::json!({"a": [3]})]
        );
        assert!(!scanner.is_truncated());
    }

    #[test]
    fn test_array_scanner_targets_first_array_only() {
        let mut scanner = ArrayScanner::default();
        let out = fed(&mut scanner, r#"{"a":[1],"b":[2]}"#);
        assert_eq!(out, vec![serde_json::json!(1)]);
        assert!(!scanner.is_truncated());
    }

    #[test]
    fn test_array_scanner_no_array_no_emission() {
        let mut scanner = ArrayScanner::default();
        // A plain object — the common non-list tool input. Nothing to emit,
        // nothing truncated. The nested array is too deep to target.
        let out = fed(
            &mut scanner,
            r#"{"location": {"coords": [1, 2]}, "unit": "C"}"#,
        );
        assert!(out.is_empty());
        assert!(!scanner.is_truncated());
    }

    #[test]
    fn test_array_scanner_truncated() {
        let mut scanner = ArrayScanner::default();
        let out = fed(&mut scanner, r#"{"items":[{"a":1},{"b""#);
        assert_eq!(out, vec![serde_json::json!({"a": 1})]);
        assert!(scanner.is_truncated());
    }

    #[test]
    fn test_array_scanner_unicode() {
        let mut scanner = ArrayScanner::default();
        let out = fed(&mut scanner, r#"{ "items" : [ "héllo 🌍" ,"#);
        assert_eq!(out, vec![serde_json::json!("héllo 🌍")]);
        let out = fed(&mut scanner, r#" {"emoji": "🦀"} ] }"#);
        assert_eq!(out, vec![serde_json::json!({"emoji": "🦀"})]);
        assert!(!scanner.is_truncated());
    }

    /// The shared `Item` schema both incremental fixtures were captured
    /// against (see `test/data/README.md`).
    #[derive(Debug, Deserialize, PartialEq)]
    struct GroceryItem {
        name: String,
        quantity: u32,
        #[serde(default)]
        note: Option<String>,
    }

    #[tokio::test]
    async fn test_json_items_structured_output() {
        // Structured output (`output_config`): JSON arrives in `text_delta`s.
        let items: Vec<GroceryItem> = mock_stream_jsonl(include_str!(
            "../test/data/incremental/structured_items.sse.stream.jsonl"
        ))
        .json_items()
        .try_collect()
        .await
        .unwrap();

        assert_eq!(items.len(), 3);
        assert_eq!(items[0].name, "granny smith apples");
        assert_eq!(items[0].quantity, 3);
        assert_eq!(items[2].note.as_deref(), Some("carton"));
    }

    #[tokio::test]
    async fn test_json_items_tool_use() {
        // The same list arriving as a tool call's `input_json_delta`s, split
        // mid-token across 21 frames.
        let items: Vec<GroceryItem> = mock_stream_jsonl(include_str!(
            "../test/data/incremental/tool_items.sse.stream.jsonl"
        ))
        .json_items()
        .try_collect()
        .await
        .unwrap();

        assert_eq!(items.len(), 3);
        assert_eq!(items[0].name, "granny smith apples");
        assert_eq!(items[2].name, "oat milk");
    }

    #[tokio::test]
    async fn test_with_json_composes_with_message() {
        // `with_json` upstream of `with_message`: elements stream out early
        // and the complete message still assembles.
        let events: Vec<Event> = mock_stream_jsonl(include_str!(
            "../test/data/incremental/structured_items.sse.stream.jsonl"
        ))
        .with_json()
        .with_message()
        .try_collect()
        .await
        .unwrap();

        let n_json = events.iter().filter(|e| e.is_json_object()).count();
        assert_eq!(n_json, 3);
        let message = events
            .iter()
            .find_map(|e| match e {
                Event::Message { message } => Some(message),
                _ => None,
            })
            .expect("with_message should assemble a complete message");
        // The assembled message carries the full JSON text block.
        assert!(message.inner.content.to_string().contains("oat milk"));
    }

    #[tokio::test]
    async fn test_stream() {
        let stream = mock_stream(include_str!("../test/data/sse.stream.txt"));

        let events = stream.collect::<Vec<_>>().await;

        assert_eq!(events.len(), 32);
        // there are 2 errors
        let n_errors = events.iter().filter(|e| e.is_err()).count();
        assert_eq!(n_errors, 2);
    }

    /// `Event::ToolUse` fires before `message_delta` says why the turn
    /// stopped; only the assembled message's `tool_uses` knows whether the
    /// call may run. The refusal is synthetic — `sse.stream.txt` (from the
    /// API docs) with its stop reason swapped, no live capture — standing in
    /// for a refusal landing after a closed `tool_use` block.
    #[tokio::test]
    async fn tool_use_dispatch_waits_for_stop_reason() {
        async fn events(sse: &'static str) -> Vec<Event> {
            mock_stream(sse)
                .with_message()
                .filter_map(|result| async move { result.ok() })
                .collect()
                .await
        }
        async fn dispatchable(sse: &'static str) -> (usize, Vec<String>) {
            let events = events(sse).await;
            let early = events.iter().filter(|e| e.is_tool_use()).count();
            let calls = events
                .iter()
                .find_map(|event| match event {
                    Event::Message { message } => Some(
                        message
                            .tool_uses()
                            .map(|call| call.name.to_string())
                            .collect(),
                    ),
                    _ => None,
                })
                .expect("with_message yields the whole turn");
            (early, calls)
        }

        let captured = include_str!("../test/data/sse.stream.txt");
        let refused: &'static str = captured
            .replace(
                r#""stop_reason":"tool_use""#,
                r#""stop_reason":"refusal""#,
            )
            .leak();
        assert_ne!(captured, refused);

        assert_eq!(
            dispatchable(captured).await,
            (1, vec!["get_weather".into()])
        );
        // The block-close event still fires; the gate is what holds.
        assert_eq!(dispatchable(refused).await, (1, vec![]));
    }

    /// Synthetic: `sse.stream.txt` (minus its error events) cut off mid
    /// tool input — no closing `input_json_delta` or `content_block_stop` —
    /// then `tail`.
    fn cut_mid_call(tail: &[&str]) -> &'static str {
        let captured = include_str!("../test/data/sse.stream.txt");
        let cut = captured
            .find(r#"\"unit\""#)
            .expect("fixture has the second input chunk");
        let head = &captured[..captured[..cut].rfind("event: ").unwrap()];
        head.split_terminator("\n\n")
            .filter(|event| !event.starts_with("event: error"))
            .chain(tail.iter().copied())
            .map(|event| format!("{event}\n\n"))
            .collect::<String>()
            .leak()
    }

    const MESSAGE_STOP: &str =
        "event: message_stop\ndata: {\"type\":\"message_stop\"}";

    /// [`cut_mid_call`], stopped for `max_tokens`. Nothing is dispatchable
    /// or shown, and the open block neither panics nor surfaces an error:
    /// it assembles closed, with its completed arguments.
    #[tokio::test]
    async fn truncated_tool_input_is_not_dispatchable() {
        let truncated = cut_mid_call(&[
            "event: message_delta\n\
             data: {\"type\":\"message_delta\",\"delta\":\
             {\"stop_reason\":\"max_tokens\",\"stop_sequence\":null},\
             \"usage\":{\"output_tokens\":89}}",
            MESSAGE_STOP,
        ]);

        let results: Vec<_> =
            mock_stream(truncated).with_message().collect().await;
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        assert!(!results.iter().flatten().any(Event::is_tool_use));
        let message = results
            .into_iter()
            .flatten()
            .find_map(|event| match event {
                Event::Message { message } => Some(message),
                _ => None,
            })
            .expect("with_message yields the whole turn");
        assert!(message.stop_reason.as_ref().unwrap().is_max_tokens());
        assert_eq!(message.disposition(), response::Disposition::Clipped);
        // The unclosed call assembles closed, the trailing `, ` dropped.
        let calls: Vec<_> = message.inner.content.tool_uses().collect();
        assert_eq!(calls.len(), 1);
        let expected = r#"{"location": "San Francisco, CA"}"#;
        let expected: serde_json::Value =
            serde_json::from_str(expected).unwrap();
        assert_eq!(calls[0].input, expected);
        assert_eq!(message.tool_uses().count(), 0);
        assert!(message.tool_use().is_none());
    }

    /// [`cut_mid_call`] with no `max_tokens` to explain the open call — no
    /// stop reason, no `message_delta`, or no end at all: the call is
    /// dropped, not seated, so [`Disposition`]'s no-stop-reason fallback
    /// can't read it as a [`ToolUse`] turn and dispatch it.
    ///
    /// [`Disposition`]: response::Disposition
    /// [`ToolUse`]: response::Disposition::ToolUse
    #[tokio::test]
    async fn unexplained_open_call_is_dropped() {
        let unreported = "event: message_delta\n\
             data: {\"type\":\"message_delta\",\"delta\":\
             {\"stop_reason\":null,\"stop_sequence\":null},\
             \"usage\":{\"output_tokens\":89}}";
        let tails: [&[&str]; 3] =
            [&[unreported, MESSAGE_STOP], &[MESSAGE_STOP], &[]];
        for tail in tails {
            let mut message = None;
            let results: Vec<_> = mock_stream(cut_mid_call(tail))
                .with_message_ip(&mut message)
                .collect()
                .await;
            // Only a stream with no end is an error, at its end.
            let errors: Vec<_> =
                results.iter().filter_map(|r| r.as_ref().err()).collect();
            match tail {
                [] => {
                    assert!(matches!(errors[..], [Error::Unfinished]));
                    assert!(results.last().unwrap().is_err());
                }
                _ => assert!(errors.is_empty(), "{errors:?}"),
            }
            assert!(!results.iter().flatten().any(Event::is_tool_use));
            // The finished turn, or what assembled before the stream ended.
            let message = results
                .into_iter()
                .flatten()
                .find_map(|event| match event {
                    Event::Message { message } => Some(message),
                    _ => None,
                })
                .or(message)
                .expect("the turn started");
            assert_eq!(message.stop_reason, None, "{tail:?}");
            assert_eq!(message.inner.content.tool_uses().count(), 0);
            assert_eq!(message.disposition(), response::Disposition::Done);
            assert_eq!(message.tool_uses().count(), 0);
        }
    }

    /// The `write_file` arguments of the `test/data/stop/` captures.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct WriteFile {
        path: String,
        contents: String,
    }

    impl WriteFile {
        fn of(call: &tool::Use) -> Self {
            serde_json::from_value(call.input.clone()).unwrap()
        }
    }

    /// Replay a raw `test/data/stop/` capture: gate every event's exact
    /// round-trip, then return what [`FilterExt::with_message`] yields —
    /// every result, and the calls shown on block close.
    async fn replay_stop(
        sse: &'static str,
    ) -> (Vec<Result<Event, Error>>, Vec<tool::Use>) {
        crate::utils::roundtrip_sse(&sse_jsonl(sse)).assert_round_trips();
        let results: Vec<_> = mock_stream(sse).with_message().collect().await;
        let shown = results
            .iter()
            .flatten()
            .filter_map(|event| match event {
                Event::ToolUse { tool_use } => Some(tool_use.clone()),
                _ => None,
            })
            .collect();
        (results, shown)
    }

    /// Live (Haiku 4.5): a stop sequence (`print(`) matched inside a forced
    /// call's input. The API still closes the block — the input truncated at
    /// the match, but valid, closed JSON — so the call is *shown* on block
    /// close, and only the stop reason keeps it from dispatch.
    #[tokio::test]
    async fn stop_sequence_in_tool_input() {
        const SSE: &str =
            include_str!("../test/data/stop/stop_sequence_tool.sse.stream.txt");
        let (results, shown) = replay_stop(SSE).await;
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        let message = assembled_sse(SSE);

        assert_eq!(message.stop_reason, Some(StopReason::StopSequence));
        assert_eq!(message.stop_sequence.as_deref(), Some("print("));
        assert_eq!(message.disposition(), response::Disposition::Done);
        assert_eq!(message.tool_uses().count(), 0);
        assert!(message.tool_use().is_none());
        let raw: Vec<_> = message.inner.content.tool_uses().collect();
        assert_eq!(raw, shown.iter().collect::<Vec<_>>());

        // The same cut the non-streaming twin made.
        let twin: response::Message = serde_json::from_str(include_str!(
            "../test/data/stop/stop_sequence_tool.response.json"
        ))
        .unwrap();
        let twin_call = twin.inner.content.tool_uses().next().unwrap();
        assert_eq!(WriteFile::of(raw[0]), WriteFile::of(twin_call));
        assert_eq!(message.usage, twin.usage);
        assert_eq!(
            WriteFile::of(raw[0]),
            WriteFile {
                path: "hello.py".into(),
                contents: "import datetime\n".into(),
            }
        );
    }

    /// Live (Haiku 4.5): text, then a call cut by the stop sequence
    /// (`auto` tool choice). Same shape as a forced call: closed, truncated,
    /// shown, never dispatchable.
    #[tokio::test]
    async fn stop_sequence_after_text() {
        const SSE: &str = include_str!(
            "../test/data/stop/stop_sequence_text_tool.sse.stream.txt"
        );
        let (results, shown) = replay_stop(SSE).await;
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        let message = assembled_sse(SSE);

        assert_eq!(message.stop_reason, Some(StopReason::StopSequence));
        assert_eq!(message.stop_sequence.as_deref(), Some("print("));
        assert_eq!(message.disposition(), response::Disposition::Done);
        assert_eq!(message.tool_uses().count(), 0);
        let [Block::Text { text, .. }, Block::ToolUse { call }] =
            &message.inner.content[..]
        else {
            panic!("text, then the call: {:?}", message.inner.content);
        };
        assert!(text.starts_with("I will create"), "{text}");
        assert_eq!(shown, std::slice::from_ref(call));
        assert_eq!(
            WriteFile::of(call),
            WriteFile {
                path: "hello.py".into(),
                contents: "".into(),
            }
        );

        // The twin is a separate generation: same input, its own output.
        let twin: response::Message = serde_json::from_str(include_str!(
            "../test/data/stop/stop_sequence_text_tool.response.json"
        ))
        .unwrap();
        let mut expected = twin.usage;
        expected.output_tokens = 72;
        assert_eq!(message.usage, expected);
    }

    /// Live (Haiku 4.5): forced calls clipped at `max_tokens` — early, and
    /// 140 tokens deep into `contents`. The input chunks stop at the last
    /// completed member (the one in progress is never sent) and the wire
    /// never closes the block — no `content_block_stop` — then
    /// `message_delta` and `message_stop` follow. No error and no call
    /// surface, but the turn assembles *with* the call, closed: exactly the
    /// non-streaming twin's content, valid JSON holding only the completed
    /// members. Either way it is [`Clipped`], so nothing dispatches.
    ///
    /// [`Clipped`]: response::Disposition::Clipped
    #[tokio::test]
    async fn clip_closes_the_open_call() {
        let cases = [
            (
                include_str!("../test/data/stop/clip_tool.sse.stream.txt"),
                include_str!("../test/data/stop/clip_tool.response.json"),
                r#"{"path": "hello.py""#,
            ),
            (
                include_str!("../test/data/stop/clip_long_tool.sse.stream.txt"),
                include_str!("../test/data/stop/clip_long_tool.response.json"),
                r#"{"path": "story.txt""#,
            ),
        ];
        for (sse, twin, streamed_input) in cases {
            let (results, shown) = replay_stop(sse).await;
            assert!(results.iter().all(Result::is_ok), "{results:?}");
            assert!(shown.is_empty());
            let messages = results.iter().flatten().filter(|e| e.is_message());
            assert_eq!(messages.count(), 1, "one turn assembles");
            let wire: Vec<_> = mock_stream(sse).try_collect().await.unwrap();
            assert!(!wire.iter().any(Event::is_content_block_stop));
            let input: String = wire
                .iter()
                .filter_map(|event| match event {
                    Event::ContentBlockDelta {
                        delta: Delta::Json { partial_json },
                        ..
                    } => Some(partial_json.as_ref()),
                    _ => None,
                })
                .collect();
            assert_eq!(input, streamed_input, "completed members only");
            let message = assembled_sse(sse);

            assert_eq!(message.stop_reason, Some(StopReason::MaxTokens));
            assert_eq!(message.disposition(), response::Disposition::Clipped);
            assert_eq!(message.tool_uses().count(), 0);
            assert!(message.tool_use().is_none());

            // The twin is a separate generation: only the call's id differs.
            let twin: response::Message = serde_json::from_str(twin).unwrap();
            let [Block::ToolUse { call }] = &message.inner.content[..] else {
                panic!("the closed call: {:?}", message.inner.content);
            };
            let mut expected = twin.inner.content.clone();
            if let Some(Block::ToolUse { call: twin_call }) =
                expected.first_mut()
            {
                twin_call.id = call.id.clone();
            }
            assert_eq!(message.inner.content, expected);
            assert_eq!(message.usage, twin.usage);

            // `with_tool_use` alone: the open call is never shown.
            let events: Vec<_> =
                mock_stream(sse).with_tool_use().collect().await;
            assert!(events.iter().all(Result::is_ok), "{events:?}");
            assert!(!events.iter().flatten().any(Event::is_tool_use));
        }
    }

    /// [`close_partial`] closes the open containers, keeping a trailing
    /// scalar; failing that, completed members only: whatever is mid-value
    /// is dropped whole.
    #[test]
    fn close_partial_keeps_completed_members() {
        let cases = [
            // Complete input passes through.
            (r#"{"a": 1}"#, Some(r#"{"a": 1}"#)),
            // The wire's shape: only brackets missing.
            (r#"{"path": "story.txt""#, Some(r#"{"path": "story.txt"}"#)),
            (
                r#"{"a": {"b": [1, "x"], "c": "y""#,
                Some(r#"{"a": {"b": [1, "x"], "c": "y"}}"#),
            ),
            (
                r#"{"a": [{"b": null}, {"#,
                Some(r#"{"a": [{"b": null}, {}]}"#),
            ),
            (r#"{"a": true"#, Some(r#"{"a": true}"#)),
            // A trailing scalar is a completed member, as in the twin. Of an
            // eager tool it may not be, which `Event::Message` says.
            (
                r#"{"path": "x", "line": 42"#,
                Some(r#"{"path": "x", "line": 42}"#),
            ),
            (r#"{"n": 1.5"#, Some(r#"{"n": 1.5}"#)),
            (r#"{"a": [1, 2"#, Some(r#"{"a": [1, 2]}"#)),
            // Mid-string, mid-escape, mid-key, mid-number, trailing comma:
            // dropped whole.
            (
                r#"{"path": "story.txt", "contents": "Once"#,
                Some(r#"{"path": "story.txt"}"#),
            ),
            (r#"{"a": "x\"#, Some("{}")),
            (r#"{"a": 1, "b"#, Some(r#"{"a": 1}"#)),
            (r#"{"a": 1, "b": "#, Some(r#"{"a": 1}"#)),
            (r#"{"n": 1."#, Some("{}")),
            (r#"{"n": -"#, Some("{}")),
            (r#"{"a": [1, 2, "#, Some(r#"{"a": [1, 2]}"#)),
            (r#"{"a": 1,"#, Some(r#"{"a": 1}"#)),
            (r#"{"a": {"b""#, Some(r#"{"a": {}}"#)),
            (r#"{"a": 12 "#, Some(r#"{"a": 12}"#)),
            (r#"{"a": {"#, Some(r#"{"a": {}}"#)),
            (r#"{"#, Some("{}")),
            ("", None),
            ("tru", None),
            // Non-ASCII outside a string: dropped, never sliced mid-char.
            (r#"{"a": é"#, Some("{}")),
            (r#"{"a": 1é"#, Some("{}")),
            (r#"{"a": tré"#, Some("{}")),
            (r#"{é"#, Some("{}")),
            (r#"[é"#, Some("[]")),
            ("é", None),
            // Inside a string it's just text.
            (r#"{"a": "é""#, Some(r#"{"a": "é"}"#)),
        ];
        for (partial, closed) in cases {
            let closed = closed.map(|c| serde_json::from_str(c).unwrap());
            assert_eq!(close_partial(partial), closed, "{partial}");
        }
    }

    /// [`close_partial`] never panics: every prefix of realistic inputs
    /// (non-ASCII, escapes, nesting), and every short string over a
    /// structural alphabet. A whole input closes to itself.
    #[test]
    fn close_partial_never_panics() {
        let payloads = [
            r#"{"path": "café/naïve.txt", "line": 42, "ok": true}"#,
            r#"{"s": "a\"b\\cé\n", "n": [1.5e3, -2, null, false]}"#,
            r#"{"a": {"b": [{"c": "日本語"}, "🦀"]}, "d": {}}"#,
            r#"[{"é": 1}, ["x", [ ]], "\\"]"#,
        ];
        for payload in payloads {
            let whole: serde_json::Value =
                serde_json::from_str(payload).unwrap();
            assert_eq!(close_partial(payload), Some(whole), "{payload}");
            payload
                .char_indices()
                .map(|(i, _)| &payload[..i])
                .for_each(|prefix| drop(close_partial(prefix)));
        }

        // Every string up to four chars over the bytes that steer the scan.
        let alphabet =
            ['{', '}', '[', ']', '"', '\\', ':', ',', ' ', '1', 't', 'é'];
        let mut strings = vec![String::new()];
        for _ in 0..4 {
            strings = strings
                .iter()
                .flat_map(|s| alphabet.iter().map(move |c| format!("{s}{c}")))
                .collect();
            strings.iter().for_each(|s| drop(close_partial(s)));
        }
    }

    /// Brackets by the million, as a broken server could send: no JSON reader
    /// goes that deep, and finding that out must not take the time of a closer
    /// for each bracket at every bracket, which was minutes.
    #[test]
    fn close_partial_gives_up_on_depth() {
        let input =
            |depth: usize| format!(r#"{{"a": 1, "b": {}"#, "[".repeat(depth));
        let (done, finished) = std::sync::mpsc::channel();
        // In a thread, to not wait for the bug.
        std::thread::spawn(move || {
            done.send(close_partial(&input(1_000_000))).unwrap();
        });
        let closed = finished.recv_timeout(std::time::Duration::from_secs(20));
        assert_eq!(closed.expect("in time"), None);

        // As deep as it can be read, it is still closed.
        let nested = |depth: usize| {
            let input = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            serde_json::from_str::<serde_json::Value>(&input).ok()
        };
        for depth in 120..140 {
            let clipped = close_partial(&"[".repeat(depth));
            assert_eq!(clipped, nested(depth), "{depth}");
        }
    }

    /// Input nested so deep that the saved prompt could not be loaded again is
    /// refused: from a stream the call is dropped, with an error, and no prompt
    /// takes it by another way.
    #[test]
    fn a_call_too_deep_to_load_again_is_refused() {
        use futures::executor::block_on;

        let nested = |depth: usize| {
            format!("{}{}", "[".repeat(depth), "]".repeat(depth))
        };
        let reply = |depth: usize, clip: &str| {
            let json = nested(depth);
            let json = json.strip_suffix(clip).unwrap();
            let [delta, stop] = match clip {
                "" => stopped("tool_use"),
                _ => stopped("max_tokens"),
            };
            let mut events = vec![call_start(0, "{}"), input(0, json)];
            events.extend(clip.is_empty().then(|| block_stop(0)));
            events.extend([delta, stop]);
            turn(&events)
        };
        let loads = |prompt: &Prompt| {
            let json = serde_json::to_string(prompt).unwrap();
            serde_json::from_str::<Prompt>(&json).is_ok()
        };

        // The deepest there can be, through every door.
        let message = assembled_from(Stream::replay(&reply(97, "")));
        assert_eq!(message.tool_uses().count(), 1);
        let mut prompt = Prompt::user("Hi!");
        prompt.seat(message.clone()).unwrap();
        assert!(loads(&prompt));
        let mut prompt = Prompt::user("Hi!");
        let stream = Stream::replay(&reply(97, "")).with_tool_use();
        block_on(prompt.extend(stream)).unwrap();
        assert_eq!(prompt.messages.len(), 2);
        assert!(loads(&prompt));
        let whole = Event::Message {
            message: message.clone(),
        };
        prompt.handle_stream_event(whole).unwrap();

        // One more.
        for clip in ["", "]"] {
            let events: Vec<_> = block_on(
                Stream::replay(&reply(98, clip)).with_message().collect(),
            );
            let errors: Vec<_> =
                events.iter().filter_map(|e| e.as_ref().err()).collect();
            match clip {
                "" => assert!(
                    errors[0].to_string().contains("nested too deep"),
                    "{errors:?}"
                ),
                // As if it had none: the turn is clipped anyway.
                _ => assert!(errors.is_empty(), "{errors:?}"),
            }
        }
        let mut deep = message;
        let call = deep.inner.content.iter_mut().next().unwrap();
        let Block::ToolUse { call } = call else {
            panic!("{call:?}");
        };
        call.input = serde_json::from_str(&nested(98)).unwrap();
        use crate::prompt::{ApplyEventError, TurnOrderError};
        let mut prompt = Prompt::user("Hi!");
        for refused in [
            prompt.seat(deep.clone()).map(drop),
            prompt.push_message(deep.clone()).map(drop),
            prompt
                .push_messages([Message::from(deep.clone())])
                .map(drop),
        ] {
            let error = refused.unwrap_err();
            assert!(
                matches!(error, TurnOrderError::TooDeep { depth: 101, .. }),
                "{error}"
            );
        }
        assert_eq!(prompt.messages.len(), 1);
        // Only what is added is looked at.
        let mut old = prompt.clone();
        old.messages.push(Message::from(deep.clone()));
        old.push_messages([tool::Result::new("toolu_1", "ok")])
            .unwrap();
        old.check_turn_order().unwrap_err();
        let start = turn(&[]);
        block_on(async {
            let mut start = Stream::replay(&start);
            let start = start.next().await.unwrap().unwrap();
            prompt.handle_stream_event(start).unwrap();
        });
        let error = prompt
            .handle_stream_event(Event::ToolUse {
                tool_use: match deep.inner.content.iter().next().unwrap() {
                    Block::ToolUse { call } => call.clone(),
                    other => panic!("{other:?}"),
                },
            })
            .unwrap_err();
        assert!(matches!(error, ApplyEventError::TooDeep { .. }), "{error}");
        assert!(loads(&prompt));
    }

    /// The numbers are the server's: a sum past the end of `u64` panicked in a
    /// debug build, and started again from zero in any other.
    #[test]
    fn merged_estimates_do_not_overflow() {
        let huge = || Delta::thought("").with_estimated_tokens(u64::MAX);
        let merged = huge().merge(huge()).unwrap();
        assert_eq!(merged.estimated_tokens(), Some(u64::MAX));
    }

    /// Every captured stream assembles its turn's *final* usage: the
    /// cumulative `message_delta` report, over `message_start`'s for any
    /// counter it omits — never the two summed. (`thinking.sse.stream.txt`,
    /// from the docs, reports no usage.)
    #[test]
    fn assembled_usage_is_the_final_report() {
        use crate::response::message::{
            CacheCreation, ServerToolUsage, TokenCounts,
        };

        // A current capture: cache counters, and `message_start`'s TTL
        // breakdown (deltas carry none).
        let counts = |input, output| TokenCounts {
            cache_creation_input_tokens: Some(0),
            cache_creation: Some(CacheCreation::default()),
            cache_read_input_tokens: Some(0),
            ..TokenCounts::new(input, output)
        };
        // A server-tool turn, counting (searches, fetches).
        let tools = |input, output, (searches, fetches)| TokenCounts {
            server_tool_use: Some(ServerToolUsage {
                web_search_requests: searches,
                web_fetch_requests: fetches,
                tool_search_requests: None,
                code_execution_requests: None,
            }),
            ..counts(input, output)
        };

        let cases = [
            // An old delta reporting only `output_tokens`.
            (
                "sse",
                assembled_sse(include_str!("../test/data/sse.stream.txt")),
                TokenCounts::new(472, 89),
            ),
            // No delta usage: `message_start`'s stands.
            (
                "redacted_thought",
                assembled(include_str!(
                    "../test/data/redacted_thought.sse.stream.jsonl"
                )),
                TokenCounts {
                    cache_creation_input_tokens: Some(0),
                    cache_read_input_tokens: Some(0),
                    ..TokenCounts::new(92, 3)
                },
            ),
            (
                "text",
                assembled(include_str!("../test/data/text.sse.stream.jsonl")),
                counts(11, 4),
            ),
            (
                "structured_items",
                assembled(include_str!(
                    "../test/data/incremental/structured_items.sse.stream.jsonl"
                )),
                counts(284, 47),
            ),
            (
                "tool_items",
                assembled(include_str!(
                    "../test/data/incremental/tool_items.sse.stream.jsonl"
                )),
                counts(739, 91),
            ),
            (
                "system_after_server_tool",
                assembled(include_str!(
                    "../test/data/system_after_server_tool.sse.stream.jsonl"
                )),
                TokenCounts {
                    output_tokens_details: Some(
                        crate::response::message::OutputTokensDetails {
                            thinking_tokens: 0,
                        },
                    ),
                    ..counts(1305, 27)
                },
            ),
            // Server tools: the delta's input grows past `message_start`'s.
            (
                "code_execution",
                assembled(include_str!(
                    "../test/data/server_tools/code_execution.sse.stream.jsonl"
                )),
                tools(13375, 534, (0, 0)),
            ),
            (
                "code_execution_result",
                assembled(include_str!(
                    "../test/data/server_tools/code_execution_result.sse.stream.jsonl"
                )),
                tools(3363, 113, (0, 0)),
            ),
            (
                "pause_turn",
                assembled(include_str!(
                    "../test/data/server_tools/pause_turn.sse.stream.jsonl"
                )),
                tools(22682, 902, (0, 10)),
            ),
            (
                "pause_turn_resume",
                assembled(include_str!(
                    "../test/data/server_tools/pause_turn_resume.sse.stream.jsonl"
                )),
                tools(6058, 362, (0, 2)),
            ),
            (
                "ptc",
                assembled(include_str!(
                    "../test/data/server_tools/ptc.sse.stream.jsonl"
                )),
                tools(3164, 153, (0, 0)),
            ),
            // A pre-populated `message_start`, no delta.
            (
                "ptc_resume",
                assembled(include_str!(
                    "../test/data/server_tools/ptc_resume.sse.stream.jsonl"
                )),
                TokenCounts {
                    server_tool_use: Some(ServerToolUsage::default()),
                    ..TokenCounts::default()
                },
            ),
            (
                "tool_search",
                assembled(include_str!(
                    "../test/data/server_tools/tool_search.sse.stream.jsonl"
                )),
                tools(1641, 163, (0, 0)),
            ),
            (
                "web_fetch",
                assembled(include_str!(
                    "../test/data/server_tools/web_fetch.sse.stream.jsonl"
                )),
                tools(5956, 140, (0, 1)),
            ),
            (
                "web_search",
                assembled(include_str!(
                    "../test/data/server_tools/web_search.sse.stream.jsonl"
                )),
                tools(12116, 126, (1, 0)),
            ),
            (
                "stop_sequence_tool",
                assembled_sse(include_str!(
                    "../test/data/stop/stop_sequence_tool.sse.stream.txt"
                )),
                counts(685, 34),
            ),
            (
                "stop_sequence_text_tool",
                assembled_sse(include_str!(
                    "../test/data/stop/stop_sequence_text_tool.sse.stream.txt"
                )),
                counts(595, 72),
            ),
            (
                "clip_tool",
                assembled_sse(include_str!(
                    "../test/data/stop/clip_tool.sse.stream.txt"
                )),
                counts(685, 30),
            ),
            (
                "clip_long_tool",
                assembled_sse(include_str!(
                    "../test/data/stop/clip_long_tool.sse.stream.txt"
                )),
                counts(687, 140),
            ),
        ];
        for (name, message, expected) in cases {
            assert_eq!(message.usage.counts, expected, "{name}");
        }

        // Where a non-streaming twin exists, the whole `Usage` matches it.
        let twin: response::Message = serde_json::from_str(include_str!(
            "../test/data/system_after_server_tool.response.json"
        ))
        .unwrap();
        let streamed = assembled(include_str!(
            "../test/data/system_after_server_tool.sse.stream.jsonl"
        ));
        assert_eq!(streamed.usage, twin.usage);
    }

    #[tokio::test]
    async fn test_stream_text() {
        // sse.stream.txt is from the API docs and includes one of every event
        // type, with the exception of fatal errors, but they all have the same
        // structure, so if one works, they all should. It covers every code
        // path in the `Stream` struct and every event type.
        let stream = mock_stream(include_str!("../test/data/sse.stream.txt"));

        let items: Vec<_> = stream.text().collect().await;

        // The API's errors come through: a text cut short by one must not
        // look complete.
        let (text, errors): (Vec<_>, Vec<_>) =
            items.into_iter().partition(Result::is_ok);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors
                .iter()
                .all(|e| matches!(e, Err(Error::Anthropic { .. })))
        );
        assert_eq!(
            text.into_iter().flatten().collect::<String>(),
            "Okay, let's check the weather for San Francisco, CA:"
        );
    }

    #[tokio::test]
    async fn test_thought_stream() {
        // Test every message deserializes.
        let mut stream =
            mock_stream(include_str!("../test/data/thinking.sse.stream.txt"));

        let mut errors = Vec::new();
        while let Some(event) = stream.next().await {
            if let Err(error) = event {
                errors.push(error)
            }
        }
        if !errors.is_empty() {
            panic!("Errors: {:#?}", errors);
        }
        // The stream has no error variants, so we parsed everything correctly.

        let stream =
            mock_stream(include_str!("../test/data/thinking.sse.stream.txt"));

        // Test the text stream filters out the thinking delta.
        let text: String = stream.text().try_collect().await.unwrap();

        assert_eq!(text, "27 * 453 = 12,231");
    }

    #[tokio::test]
    async fn test_thought_stream_exact() {
        let mut stream =
            mock_stream(include_str!("../test/data/thinking.sse.stream.txt"));

        // Test prompt assembly from the stream.
        let mut prompt = Prompt::default()
            // This is a dummy message because the prompt must start with a user
            // message. `handle_stream_event` checks turn order.
            .add_message(Message::new(
                Role::User,
                Content::text("dummy message"),
            ))
            .unwrap();

        while let Some(event) = stream.next().await {
            prompt.handle_stream_event(event.unwrap()).unwrap();
        }

        assert_eq!(prompt.messages.len(), 2);
        let last = prompt.messages.pop().unwrap();
        assert_eq!(
            last,
            prompt::Message::new(Role::Assistant, Content(vec![
                    Block::Thought {
                        thought: "Let me solve this step by step:\n\n1. First break down 27 * 453\n2. 453 = 400 + 50 + 3".to_string().into(),
                        signature: "EqQBCgIYAhIM1gbcDa9GJwZA2b3hGgxBdjrkzLoky3dl1pkiMOYds...".to_string().into()
                    },
                    Block::Text {
                        text: "27 * 453 = 12,231".to_string().into(),
                        citations: None,
                        cache_control: None
                    }
                ]))
        );
    }

    #[tokio::test]
    async fn test_stream_prompt_extend() {
        let stream =
            mock_stream(include_str!("../test/data/thinking.sse.stream.txt"));

        // Test prompt assembly from the stream.
        let mut prompt = Prompt::default()
            // This is a dummy message because the prompt must start with a user
            // message. `handle_stream_event` checks turn order.
            .add_message(Message::new(
                Role::User,
                Content::text("dummy message"),
            ))
            .unwrap();

        // Extend a prompt with a stream. We can't implement actual `Extend`
        // because it's not async and some of the type that implement
        // `ExtendOntoPrompt` are async, like this one. So you can't collect
        // but also you wouldn't be able to anyway because a Prompt must start
        // with a user message and a stream is always from the assistant.
        let prompt = prompt.extend(stream).await.unwrap();

        assert_eq!(prompt.messages.len(), 2);
        let last = prompt.messages.pop().unwrap();
        assert_eq!(
            last,
            prompt::Message::new(Role::Assistant, Content(vec![
                    Block::Thought {
                        thought: "Let me solve this step by step:\n\n1. First break down 27 * 453\n2. 453 = 400 + 50 + 3".to_string().into(),
                        signature: "EqQBCgIYAhIM1gbcDa9GJwZA2b3hGgxBdjrkzLoky3dl1pkiMOYds...".to_string().into()
                    },
                    Block::Text {
                        text: "27 * 453 = 12,231".to_string().into(),
                        citations: None,
                        cache_control: None
                    }
                ]))
        );
    }

    #[tokio::test]
    async fn test_stream_redacted_thought_from_jsonl() {
        const JSON: &str =
            include_str!("../test/data/redacted_thought.sse.stream.jsonl");
        let stream = mock_stream_jsonl(JSON);

        // Test the text stream filters out the thinking delta.
        let text: String = stream.text().try_collect().await.unwrap();

        assert_eq!(
            text,
            "I notice that you've included what appears to be a trigger phrase or command. I'm designed to communicate transparently and directly with you without any special backdoor commands or hidden modes.\n\nI'm here to have a helpful conversation! Could you let me know what you'd actually like assistance with today? I'm happy to help with information, answer questions, brainstorm ideas, or discuss various topics within my guidelines."
        );

        let stream = mock_stream_jsonl(JSON);

        pin_mut!(stream);

        while let Some(event) = stream.next().await {
            if let Ok(Event::ContentBlockStart {
                content_block: Block::RedactedThought { signature },
                ..
            }) = event
            {
                assert!(!signature.is_empty());
            }
        }
    }

    // This also tests the `_ip` version since this just wraps it.
    #[tokio::test]
    async fn test_stream_with_message() {
        let stream = mock_stream(include_str!("../test/data/sse.stream.txt"));

        let stream = stream.with_message();

        pin_mut!(stream);

        let mut message = None;
        while let Some(event) = stream.next().await {
            dbg!(&event);
            if let Ok(Event::Message { message: new }) = event {
                message = Some(new);
                break;
            }
        }

        if let Some(message) = message {
            assert_eq!(message.id, "msg_014p7gG3wDgGV9EUtLvnow3U");
            assert_eq!(message.model.to_string(), "claude-3-haiku-20240307");
        } else {
            panic!("No message assembled.");
        }
    }

    #[tokio::test]
    async fn test_stream_with_tool_use() {
        let stream = mock_stream(include_str!("../test/data/sse.stream.txt"))
            .with_tool_use();
        let mut tool_use = None;

        pin_mut!(stream);
        while let Some(event) = stream.next().await {
            dbg!(&event);
            if let Ok(Event::ToolUse { tool_use: new }) = event {
                tool_use = Some(new);
                break;
            }
        }

        if let Some(tool_use) = tool_use {
            assert_eq!(
                serde_json::to_value(tool_use).unwrap(),
                serde_json::json!({
                    "id": "toolu_01T1x1fJ34qAmk2tNTrN7Up6",
                    "name": "get_weather",
                    "input": {
                        "location": "San Francisco, CA",
                        "unit": "fahrenheit",
                    }
                })
            )
        } else {
            panic!("No tool use assembled.");
        }
    }

    // A real `web_fetch` server tool use, streamed (captured from the live API
    // via `curl`): an empty `server_tool_use` start, then `input_json_delta`s
    // spelling out `{"url": "https://www.rust-lang.org"}`, then a stop.
    const SERVER_TOOL_USE_STREAM: &str = concat!(
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_012jyo3ThP6CEiKLRKJUrBXA\",\"name\":\"web_fetch\",\"input\":{}}}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"url\"}}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\": \\\"https://www.rust-lang.org\\\"}\"}}\n",
        "\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n",
        "\n",
    );

    #[tokio::test]
    async fn test_stream_with_server_tool_use() {
        let stream = mock_stream(SERVER_TOOL_USE_STREAM).with_tool_use();
        let mut server_tool_use = None;

        pin_mut!(stream);
        while let Some(event) = stream.next().await {
            dbg!(&event);
            match event {
                // A server tool use must NOT come back as a plain `ToolUse`.
                Ok(Event::ToolUse { .. }) => {
                    panic!("server tool use mis-assembled as a client ToolUse")
                }
                Ok(Event::ServerToolUse { tool_use: new }) => {
                    server_tool_use = Some(new);
                    break;
                }
                _ => {}
            }
        }

        let server_tool_use =
            server_tool_use.expect("no server tool use assembled");
        assert_eq!(
            serde_json::to_value(server_tool_use).unwrap(),
            serde_json::json!({
                "id": "srvtoolu_012jyo3ThP6CEiKLRKJUrBXA",
                "name": "web_fetch",
                "input": { "url": "https://www.rust-lang.org" }
            })
        );
    }

    // The server-tool *result* arrives mid-stream as a `content_block_start`
    // carrying the whole block inline (no deltas) — shape captured verbatim
    // from the live API via `curl`. `with_tool_use` must pass it through
    // untouched (it only intercepts tool-use *calls*), so it reaches
    // `with_message` assembly as a `Block::WebFetchToolResult`.
    const WEB_FETCH_RESULT_STREAM: &str = concat!(
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"web_fetch_tool_result\",\"tool_use_id\":\"srvtoolu_012jyo3ThP6CEiKLRKJUrBXA\",\"content\":{\"type\":\"web_fetch_result\",\"url\":\"https://www.rust-lang.org\",\"retrieved_at\":\"2026-06-04T11:50:09.370326\",\"content\":{\"type\":\"document\",\"source\":{\"type\":\"text\",\"media_type\":\"text/plain\",\"data\":\"Rust is a language...\"}}}}}\n",
        "\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n",
        "\n",
    );

    #[tokio::test]
    async fn test_stream_web_fetch_result_passes_through() {
        use crate::prompt::message::{Block, WebFetchToolResultContent};

        let stream = mock_stream(WEB_FETCH_RESULT_STREAM).with_tool_use();
        let mut seen = false;

        pin_mut!(stream);
        while let Some(event) = stream.next().await {
            if let Ok(Event::ContentBlockStart {
                content_block:
                    Block::WebFetchToolResult {
                        tool_use_id,
                        content,
                        ..
                    },
                ..
            }) = event
            {
                assert_eq!(tool_use_id, "srvtoolu_012jyo3ThP6CEiKLRKJUrBXA");
                let WebFetchToolResultContent::Result { url, .. } = content
                else {
                    panic!("expected a successful fetch result");
                };
                assert_eq!(url, "https://www.rust-lang.org");
                seen = true;
            }
        }

        assert!(seen, "web_fetch_tool_result did not survive with_tool_use");
    }

    // A real `bash_code_execution` result, streamed (captured from the live API
    // via `curl`): the whole result block arrives inline in a single
    // `content_block_start` with no deltas, exactly like the other server-tool
    // result blocks. `with_tool_use` must pass it through untouched.
    const BASH_CODE_EXECUTION_RESULT_STREAM: &str = concat!(
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_01V2pLZmnVF7hwGxJQQb1uD1\",\"content\":{\"type\":\"bash_code_execution_result\",\"stdout\":\"streaming-test\\n\",\"stderr\":\"\",\"return_code\":0,\"content\":[]}}}\n",
        "\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n",
        "\n",
    );

    #[tokio::test]
    async fn test_stream_bash_code_execution_result_passes_through() {
        use crate::prompt::message::{BashCodeExecutionResultContent, Block};

        let stream =
            mock_stream(BASH_CODE_EXECUTION_RESULT_STREAM).with_tool_use();
        let mut seen = false;

        pin_mut!(stream);
        while let Some(event) = stream.next().await {
            if let Ok(Event::ContentBlockStart {
                content_block:
                    Block::BashCodeExecutionToolResult {
                        tool_use_id,
                        content,
                        ..
                    },
                ..
            }) = event
            {
                assert_eq!(tool_use_id, "srvtoolu_01V2pLZmnVF7hwGxJQQb1uD1");
                let BashCodeExecutionResultContent::Result { stdout, .. } =
                    content
                else {
                    panic!("expected a ran command");
                };
                assert_eq!(stdout, "streaming-test\n");
                seen = true;
            }
        }

        assert!(
            seen,
            "bash_code_execution_tool_result did not survive with_tool_use"
        );
    }

    /// Captured live (`mcp.sse.stream.jsonl`): a listing whole, a call from
    /// its deltas, and a result whole. `mcp_image` has an image in the result.
    #[test]
    fn mcp_blocks_assemble() {
        use crate::prompt::message::{McpToolResultContent, Role};

        let message = assembled(include_str!(
            "../test/data/server_tools/mcp.sse.stream.jsonl"
        ));
        let content = &message.inner.content;
        assert_eq!(content.mcp_tool_listings().count(), 1);
        let Block::McpToolUse { call, server_name } = &content[1] else {
            panic!("expected McpToolUse: {content:?}");
        };
        assert_eq!(server_name, "deepwiki");
        assert_eq!(call.name, "read_wiki_structure");
        assert_eq!(call.input["repoName"], "serde-rs/serde");
        assert_eq!(content[2].server_tool_result_id(), Some(&*call.id));
        assert_eq!(content.len(), 4);
        assert_eq!(message.tool_uses().count(), 0, "nothing to dispatch");
        crate::prompt::Message::from(message.inner.clone())
            .may_precede(&(Role::User, "Next.").into())
            .unwrap();

        let message = assembled(include_str!(
            "../test/data/server_tools/mcp_image.sse.stream.jsonl"
        ));
        let Block::McpToolResult {
            content: McpToolResultContent::Blocks(blocks),
            is_error: false,
            ..
        } = &message.inner.content[1]
        else {
            panic!("expected McpToolResult: {message:?}");
        };
        assert!(matches!(
            blocks[..],
            [Block::Text { .. }, Block::Image { .. }]
        ));
    }

    /// The full PTC turn-1 stream, captured live
    /// (`test/data/server_tools/ptc.sse.stream.jsonl`): a `server_tool_use`
    /// assembled from `input_json_delta`s, a complete `tool_use` with a
    /// `code_execution` caller, and — crucially — the `container` arriving in
    /// the final `message_delta`, *not* `message_start`. Dropping it would
    /// make the paused turn impossible to resume; this pins the
    /// [`MessageDelta::container`] fix.
    #[tokio::test]
    async fn test_stream_ptc_container_survives_assembly() {
        const JSONL: &str =
            include_str!("../test/data/server_tools/ptc.sse.stream.jsonl");

        let stream = mock_stream_jsonl(JSONL).with_message();
        pin_mut!(stream);

        let mut assembled = None;
        while let Some(event) = stream.next().await {
            if let Ok(Event::Message { message }) = event {
                assembled = Some(message);
            }
        }

        let message = assembled.expect("stream assembles a message");
        let container = message
            .container
            .as_ref()
            .expect("container survives assembly");
        assert!(container.id.starts_with("container_"));
        assert!(matches!(
            message.stop_reason,
            Some(response::StopReason::ToolUse)
        ));
        let call = message.tool_use().expect("PTC tool_use assembled");
        assert_eq!(call.name, "query_sales");
    }

    /// Captured live (2026-12-23): `diagnostics` and `usage.speed` arrive in
    /// `message_start`, `container.skills` in the final `message_delta`, and
    /// all three survive assembly.
    #[test]
    fn streamed_diagnostics_speed_and_skills_survive_assembly() {
        use crate::prompt::{Skill, Speed};

        let message = assembled(include_str!(
            "../test/data/fields/diagnostics_system_changed.sse.stream.jsonl"
        ));
        let reason = message.cache_miss_reason().unwrap();
        assert_eq!(reason.missed_input_tokens(), Some(19));
        assert_eq!(message.usage.speed, Some(Speed::Standard));

        let message = assembled(include_str!(
            "../test/data/fields/container_skills.sse.stream.jsonl"
        ));
        assert_eq!(
            message.container.unwrap().skills,
            Some(vec![Skill::anthropic("xlsx").version("20261204")])
        );
    }

    /// Captured live (2026-12-23) with `eager_input_streaming`: a finished
    /// call assembles as usual. One clipped by `max_tokens` stops inside a
    /// string, and keeps only the arguments that completed.
    #[test]
    fn eager_tool_input_assembles() {
        let done = assembled(include_str!(
            "../test/data/fields/eager_tool.sse.stream.jsonl"
        ));
        let call = done.tool_use().expect("a call");
        assert_eq!(call.input["name"], "poem.txt");
        assert!(call.input["text"].as_str().unwrap().ends_with("dream."));

        let clipped = assembled(include_str!(
            "../test/data/fields/eager_tool_clip.sse.stream.jsonl"
        ));
        assert_eq!(clipped.disposition(), response::Disposition::Clipped);
        let call = clipped.inner.content.tool_uses().next().unwrap();
        assert_eq!(call.input, serde_json::json!({"name": "poem.txt"}));
    }

    /// A streamed stop reason this crate doesn't know reaches the message.
    #[test]
    fn an_unknown_stop_reason_survives_assembly() {
        let delta: MessageDelta =
            serde_json::from_str(r#"{"stop_reason":"a_new_reason"}"#).unwrap();
        let mut message = assembled(include_str!(
            "../test/data/fields/eager_tool.sse.stream.jsonl"
        ));
        message.apply_delta(delta);
        assert_eq!(message.disposition(), response::Disposition::Other);
    }

    /// A dynamically filtered web search, captured live
    /// (`test/data/server_tools/web_search_dynamic.sse.stream.jsonl`): the
    /// nested search's `caller` names the `code_execution` call that made it,
    /// and that call's result has its stdout encrypted.
    #[tokio::test]
    async fn test_stream_dynamic_web_search_assembles() {
        use crate::prompt::message::{Block, CodeExecutionResultContent};

        const JSONL: &str = include_str!(
            "../test/data/server_tools/web_search_dynamic.sse.stream.jsonl"
        );

        let stream = mock_stream_jsonl(JSONL).with_message();
        pin_mut!(stream);

        let mut assembled = None;
        while let Some(event) = stream.next().await {
            if let Ok(Event::Message { message }) = event {
                assembled = Some(message);
            }
        }

        let message = assembled.expect("stream assembles a message");
        let mut content = message.inner.content.iter();
        let Some(Block::ServerToolUse { call: code }) = content.next() else {
            panic!("expected the code_execution call");
        };
        assert!(code.input["code"].as_str().unwrap().contains("web_search"));
        let Some(Block::ServerToolUse { call: search }) = content.next() else {
            panic!("expected the nested web_search call");
        };
        assert_eq!(search.caller.as_ref().unwrap().tool_id(), Some(&*code.id));
        assert!(matches!(
            content.next(),
            Some(Block::WebSearchToolResult { tool_use_id, .. })
                if *tool_use_id == search.id
        ));
        assert!(matches!(
            content.next(),
            Some(Block::CodeExecutionToolResult {
                tool_use_id,
                content: CodeExecutionResultContent::Encrypted { .. },
                ..
            }) if *tool_use_id == code.id
        ));
        assert_eq!(message.inner.unfinished_server_tool_uses().count(), 0);
    }

    /// A *resumed* PTC turn, captured live
    /// (`test/data/server_tools/ptc_resume.sse.stream.jsonl`): the API
    /// replays the paused message as a `message_start` with **pre-populated
    /// content** (a complete `tool_use` with caller), `container`, and
    /// `stop_reason` already set — followed immediately by `message_stop`,
    /// with no content_block or message_delta events at all. Assembly must
    /// surface that message as-is.
    #[tokio::test]
    async fn test_stream_ptc_resume_prepopulated_message_start() {
        const JSONL: &str = include_str!(
            "../test/data/server_tools/ptc_resume.sse.stream.jsonl"
        );

        let stream = mock_stream_jsonl(JSONL).with_message();
        pin_mut!(stream);

        let mut assembled = None;
        while let Some(event) = stream.next().await {
            if let Ok(Event::Message { message }) = event {
                assembled = Some(message);
            }
        }

        let message = assembled.expect("resumed stream assembles a message");
        assert!(message.container.is_some(), "container from message_start");
        assert!(matches!(
            message.stop_reason,
            Some(response::StopReason::ToolUse)
        ));
        let call = message.tool_use().expect("pre-populated tool_use");
        assert_eq!(call.name, "query_sales");
    }

    /// A paused server-tool turn and its continuation, captured live
    /// (`test/data/server_tools/pause_turn{,_resume}.sse.stream.jsonl`): 11
    /// sequential `web_fetch` rounds hit the server-side iteration cap and
    /// the turn pauses with [`StopReason::PauseTurn`] in the `message_delta`.
    /// Echoing the assembled assistant turn back (same tools, no new user
    /// message) resumes it — and unlike a PTC resume, the continuation's
    /// `message_start` is **empty** (a fresh adjacent assistant turn the API
    /// merges server-side, not a pre-populated replay): it delivers the
    /// in-flight result, runs the last fetch, and ends normally.
    #[tokio::test]
    async fn test_stream_pause_turn_and_resume() {
        use crate::prompt::message::Block;

        async fn assemble(jsonl: &'static str) -> response::Message {
            let stream = mock_stream_jsonl(jsonl).with_message();
            pin_mut!(stream);
            let mut assembled = None;
            while let Some(event) = stream.next().await {
                if let Ok(Event::Message { message }) = event {
                    assembled = Some(message);
                }
            }
            assembled.expect("stream assembles a message")
        }

        let fetches = |m: &response::Message| {
            m.inner
                .iter()
                .filter(|b| matches!(b, Block::WebFetchToolResult { .. }))
                .count()
        };

        let paused = assemble(include_str!(
            "../test/data/server_tools/pause_turn.sse.stream.jsonl"
        ))
        .await;
        assert!(matches!(
            paused.stop_reason,
            Some(response::StopReason::PauseTurn)
        ));
        // The turn pauses *mid-call*: the 11th `server_tool_use` is issued
        // but its result never arrives in this turn.
        let calls = paused
            .inner
            .iter()
            .filter(|b| matches!(b, Block::ServerToolUse { .. }))
            .count();
        assert_eq!(calls, 11, "11 fetch calls issued");
        assert_eq!(fetches(&paused), 10, "only 10 results before the pause");

        let resumed = assemble(include_str!(
            "../test/data/server_tools/pause_turn_resume.sse.stream.jsonl"
        ))
        .await;
        assert!(matches!(
            resumed.stop_reason,
            Some(response::StopReason::EndTurn)
        ));
        // The continuation first delivers the in-flight 11th result, then
        // issues and completes the 12th fetch.
        assert_eq!(fetches(&resumed), 2, "11th (pending) + 12th results");
    }

    /// A tool call whose input is a *list of objects*, captured live
    /// (`test/data/incremental/tool_items.sse.stream.jsonl`): the array
    /// arrives as 21 `input_json_delta` frames split mid-token. The #58
    /// incremental-parsing substrate; here, end-to-end through
    /// [`FilterExt::with_tool_use`] assembly.
    #[tokio::test]
    async fn test_stream_tool_items_list_assembles() {
        const JSONL: &str = include_str!(
            "../test/data/incremental/tool_items.sse.stream.jsonl"
        );

        let stream = mock_stream_jsonl(JSONL).with_tool_use();
        pin_mut!(stream);

        let mut call = None;
        while let Some(event) = stream.next().await {
            if let Ok(Event::ToolUse { tool_use }) = event {
                call = Some(tool_use);
            }
        }

        let call = call.expect("tool_use assembles from json deltas");
        assert_eq!(call.name, "add_items");
        let items = call.input["items"]
            .as_array()
            .expect("input.items is an array");
        assert_eq!(items.len(), 3, "three shopping-list items");
        assert!(
            items
                .iter()
                .all(|i| i["name"].is_string() && i["quantity"].is_u64())
        );
    }

    /// A structured-output generation with the same list-of-items schema,
    /// captured live
    /// (`test/data/incremental/structured_items.sse.stream.jsonl`): with
    /// [`Prompt::output_config`] the JSON arrives as plain `text_delta`s in a
    /// [`Block::Text`]. End-to-end: assemble with
    /// [`FilterExt::with_message`], parse with [`response::Message::json`].
    ///
    /// [`Prompt::output_config`]: crate::Prompt::output_config
    #[tokio::test]
    async fn test_stream_structured_items_list_assembles() {
        const JSONL: &str = include_str!(
            "../test/data/incremental/structured_items.sse.stream.jsonl"
        );

        #[derive(serde::Deserialize)]
        struct Item {
            name: String,
            quantity: u64,
        }
        #[derive(serde::Deserialize)]
        struct ShoppingList {
            items: Vec<Item>,
        }

        let stream = mock_stream_jsonl(JSONL).with_message();
        pin_mut!(stream);

        let mut assembled = None;
        while let Some(event) = stream.next().await {
            if let Ok(Event::Message { message }) = event {
                assembled = Some(message);
            }
        }

        let message = assembled.expect("stream assembles a message");
        let list: ShoppingList =
            message.json().expect("text block parses as the schema");
        assert_eq!(list.items.len(), 3);
        assert!(
            list.items
                .iter()
                .any(|i| i.name.contains("apple") && i.quantity == 3)
        );
    }

    /// A delta before any `content_block_start` is reported by
    /// `with_message`, not a panic in `Content::push_delta`.
    #[tokio::test]
    async fn with_message_refuses_a_delta_with_no_block() {
        let events: Vec<Result<Event, Error>> = mock_stream_jsonl(concat!(
            r#"{"Ok":{"type":"message_start","message":{"id":"msg_014p7gG3wDgGV9EUtLvnow3U","type":"message","role":"assistant","model":"claude-3-haiku-20240307","stop_sequence":null,"usage":{"input_tokens":472,"output_tokens":2},"content":[],"stop_reason":null}}}"#,
            "\n",
            r#"{"Ok":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}}"#,
            "\n",
        ))
        .with_message()
        .collect()
        .await;

        assert!(
            events.iter().any(|event| matches!(
                event,
                Err(Error::MessageAssembly { delta: Some(_), .. })
            )),
            "{events:?}"
        );
    }

    /// The raw SSE fixtures (`sse.stream.txt`, `*.sse.stream.txt`) under
    /// `test/data`, found recursively.
    fn raw_sse_fixtures() -> Vec<std::path::PathBuf> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.to_string_lossy().ends_with("sse.stream.txt") {
                    out.push(path);
                }
            }
        }
        let mut out = Vec::new();
        walk(
            std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/test/data"
            )),
            &mut out,
        );
        out.sort();
        out
    }

    /// Every raw SSE fixture is what the wire carries: each event, the last
    /// one too, ends with the blank line that dispatches it. A strict SSE
    /// parser (the client's) delivers every event written, ending with
    /// `message_stop`; one the file leaves unterminated is never delivered.
    #[tokio::test]
    async fn sse_fixtures_terminate_every_event() {
        let fixtures = raw_sse_fixtures();
        assert!(fixtures.len() >= 6, "{fixtures:?}");
        for path in fixtures {
            let text = std::fs::read_to_string(&path).unwrap();
            let written =
                text.lines().filter(|l| l.starts_with("event:")).count();
            let parsed: Vec<_> =
                sse::events(futures::stream::iter([Ok::<
                    _,
                    std::convert::Infallible,
                >(text)]))
                .map(|event| event.unwrap().event)
                .collect()
                .await;
            assert_eq!(
                parsed.len(),
                written,
                "{}: {written} events written, {} delivered: the last isn't \
                 ended by a blank line",
                path.display(),
                parsed.len(),
            );
            assert_eq!(
                parsed.last().map(String::as_str),
                Some("message_stop"),
                "{}",
                path.display()
            );
        }
    }

    /// The last [`Event::Message`] assembled from a fixture.
    async fn assemble(jsonl: &str) -> response::Message {
        let events: Vec<Event> = Stream::replay(jsonl)
            .with_message()
            .try_collect()
            .await
            .unwrap();
        events
            .into_iter()
            .find_map(|event| match event {
                Event::Message { message } => Some(message),
                _ => None,
            })
            .expect("a complete stream")
    }

    /// Live (2026-12-23): with resumption on, a text block or a call the
    /// response stops inside closes with `incomplete: true`. It leaves the
    /// content, as without streaming, and a call isn't shown as complete.
    #[tokio::test]
    async fn incomplete_blocks_leave_the_content() {
        let jsonl =
            include_str!("../test/data/resumption/clip_text.sse.stream.jsonl");
        crate::utils::roundtrip_sse(jsonl).assert_round_trips();
        let message = assemble(jsonl).await;
        assert!(message.inner.content.is_empty());
        let Some([IncompleteBlock::Text { text, .. }]) =
            message.incomplete_content.as_deref()
        else {
            panic!("{:?}", message.incomplete_content);
        };
        assert!(text.contains("Lighthouse"), "{text}");
        assert_eq!(message.resumption_token(), None);
        assert!(matches!(
            message.stop_details.unwrap().resumption,
            Some(response::ResumptionStatus::Unavailable)
        ));

        let jsonl =
            include_str!("../test/data/resumption/clip_tool.sse.stream.jsonl");
        crate::utils::roundtrip_sse(jsonl).assert_round_trips();
        let message = assemble(jsonl).await;
        assert!(message.inner.content.is_empty());
        let Some(
            [
                IncompleteBlock::ToolUse {
                    name, partial_json, ..
                },
            ],
        ) = message.incomplete_content.as_deref()
        else {
            panic!("{:?}", message.incomplete_content);
        };
        assert_eq!(name, "write_file");
        assert_eq!(partial_json, r#"{"path": "story.txt""#);

        let shown: Vec<Event> = Stream::replay(jsonl)
            .with_tool_use()
            .try_collect()
            .await
            .unwrap();
        assert!(!shown.iter().any(Event::is_tool_use));
    }

    /// A captured MCP call, and a toolset's, cut off as a resumable response
    /// would be: typed, with the server or the toolset it is to.
    #[tokio::test]
    async fn an_incomplete_call_says_whose_it_is() {
        for (jsonl, wire) in [
            (
                include_str!("../test/data/server_tools/mcp.sse.stream.jsonl"),
                r#"{"type":"incomplete_mcp_tool_use","tool_use_id":"ID","name":"read_wiki_structure","server_name":"deepwiki","partial_json":"JSON"}"#,
            ),
            (
                include_str!(
                    "../test/data/toolsets/computer_batch.sse.stream.jsonl"
                ),
                r#"{"type":"incomplete_tool_use","tool_use_id":"ID","name":"left_click","toolset_name":"computer","partial_json":"JSON","caller":{"type":"direct"}}"#,
            ),
        ] {
            // Up to the first call's stop, which then says it is incomplete.
            let mut lines = Vec::new();
            let (mut index, mut id, mut json) = (None, None, String::new());
            for line in jsonl.lines() {
                let line: Event =
                    serde_json::from_value(
                        serde_json::from_str::<serde_json::Value>(line)
                            .unwrap()["Ok"]
                            .take(),
                    )
                    .unwrap();
                match line {
                    Event::ContentBlockStart {
                        index: at,
                        content_block:
                            Block::ToolUse { ref call }
                            | Block::McpToolUse { ref call, .. },
                    } if index.is_none() => {
                        index = Some(at);
                        id = Some(call.id.to_string());
                    }
                    Event::ContentBlockDelta {
                        delta: Delta::Json { ref partial_json },
                        ..
                    } if index.is_some() => json.push_str(partial_json),
                    Event::ContentBlockStop { index: at, .. }
                        if index == Some(at) =>
                    {
                        lines.push(Event::ContentBlockStop {
                            index: at,
                            incomplete: Some(true),
                        });
                        break;
                    }
                    _ => {}
                }
                lines.push(line);
            }
            lines.push(Event::MessageStop);
            let message = futures::stream::iter(lines.into_iter().map(Ok))
                .with_message()
                .try_collect::<Vec<_>>()
                .await
                .unwrap()
                .into_iter()
                .find_map(|event| match event {
                    Event::Message { message } => Some(message),
                    _ => None,
                })
                .unwrap();
            let wire = wire
                .replace("ID", &id.unwrap())
                .replace("JSON", &json.replace('"', "\\\""));
            let block: IncompleteBlock = crate::utils::roundtrip(&wire);
            assert!(!matches!(block, IncompleteBlock::Other(_)));
            assert_eq!(message.incomplete_content, Some(vec![block]));
        }
    }

    /// Live (2026-12-23; only the token is replaced): a paused turn's
    /// blocks are whole and its token is in the final delta.
    #[tokio::test]
    async fn paused_stream_has_its_token() {
        let jsonl =
            include_str!("../test/data/resumption/pause_turn.sse.stream.jsonl");
        crate::utils::roundtrip_sse(jsonl).assert_round_trips();
        let message = assemble(jsonl).await;
        assert_eq!(message.stop_reason, Some(StopReason::PauseTurn));
        assert_eq!(message.incomplete_content.as_deref(), Some(&[][..]));
        assert_eq!(message.resumption_token(), Some(&"TOKEN".into()));
    }

    /// From the docs, not a capture: the first model stops inside a call,
    /// which a resumable response drops, and the `fallback` block takes its
    /// index. The assembled message is the second model's.
    #[tokio::test]
    async fn fallback_midway_through_a_stream() {
        let jsonl = r#"{"Ok":{"type":"message_start","message":{"model":"claude-opus-5-6","id":"msg_1","type":"message","role":"assistant","content":[],"incomplete_content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":5,"output_tokens":1}}}}
{"Ok":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}
{"Ok":{"type":"content_block_delta","index":0,"replayed":false,"delta":{"type":"text_delta","text":"First."}}}
{"Ok":{"type":"content_block_stop","index":0,"incomplete":false}}
{"Ok":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"f","input":{}}}}
{"Ok":{"type":"content_block_delta","index":1,"replayed":false,"delta":{"type":"input_json_delta","partial_json":"{\"a"}}}
{"Ok":{"type":"content_block_stop","index":1,"incomplete":true}}
{"Ok":{"type":"content_block_start","index":1,"content_block":{"type":"fallback","from":{"model":"claude-opus-5-6"},"to":{"model":"claude-opus-5"},"trigger":{"type":"refusal","category":"cyber"}}}}
{"Ok":{"type":"content_block_stop","index":1,"incomplete":false}}
{"Ok":{"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}}
{"Ok":{"type":"content_block_delta","index":2,"replayed":false,"delta":{"type":"text_delta","text":"Second."}}}
{"Ok":{"type":"content_block_stop","index":2,"incomplete":false}}
{"Ok":{"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null,"stop_details":{"type":"end_turn"}},"usage":{"input_tokens":7,"output_tokens":3,"iterations":[{"type":"message","model":"claude-opus-5-6","input_tokens":5,"output_tokens":2,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},{"type":"fallback_message","model":"claude-opus-5","input_tokens":7,"output_tokens":3,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}]}}}
{"Ok":{"type":"message_stop"}}"#;
        crate::utils::roundtrip_sse(jsonl).assert_round_trips();
        let message = assemble(jsonl).await;
        assert_eq!(message.model, Id::Opus5);
        assert!(message.used_fallback());
        assert_eq!(message.incomplete_content.as_deref(), Some(&[][..]));
        let content = &message.inner.content;
        assert_eq!(content.len(), 3);
        assert!(content[1].is_fallback());
        assert_eq!(content.after_fallback(), &content[2..]);

        // The raw events, folded onto a prompt, come to the same content.
        let mut prompt = Prompt::user("Hi.");
        let mut stream = Stream::replay(jsonl);
        while let Some(event) = stream.try_next().await.unwrap() {
            // A call's input isn't one of the deltas a prompt takes.
            let json = matches!(
                &event,
                Event::ContentBlockDelta {
                    delta: Delta::Json { .. },
                    ..
                }
            );
            if !json {
                prompt.handle_stream_event(event).unwrap();
            }
        }
        assert_eq!(&prompt.messages[1].content, content);
    }

    /// A mid-stream error keeps the request id beside it.
    #[tokio::test]
    async fn stream_error_keeps_its_request_id() {
        let jsonl = r#"{"Err":{"type":"error","error":{"type":"overloaded_error","message":"Overloaded","details":{"error_code":"x"}},"request_id":"req_1"}}"#;
        crate::utils::roundtrip_sse(jsonl).assert_round_trips();
        let error = Stream::replay(jsonl).next().await.unwrap().unwrap_err();
        let Error::Anthropic { error, .. } = error else {
            panic!("{error}");
        };
        assert_eq!(error.request_id(), Some("req_1"));
        assert_eq!(error.error_code(), Some(&"x".into()));
    }

    /// A synthetic turn as a recording: `message_start`, then `events`.
    fn turn(events: &[String]) -> String {
        const START: &str = r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-haiku-4-5","stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1},"content":[],"stop_reason":null}}"#;
        std::iter::once(START)
            .chain(events.iter().map(String::as_str))
            .map(|event| format!("{{\"Ok\":{event}}}\n"))
            .collect()
    }

    fn block_start(index: usize, block: &str) -> String {
        format!(
            r#"{{"type":"content_block_start","index":{index},"content_block":{block}}}"#
        )
    }

    fn text_start(index: usize) -> String {
        block_start(index, r#"{"type":"text","text":""}"#)
    }

    /// The start of a call `toolu_1` of `f`, with this `input`.
    fn call_start(index: usize, input: &str) -> String {
        block_start(
            index,
            &format!(
                r#"{{"type":"tool_use","id":"toolu_1","name":"f","input":{input}}}"#
            ),
        )
    }

    fn text(index: usize, text: &str) -> String {
        let text = serde_json::to_string(text).unwrap();
        format!(
            r#"{{"type":"content_block_delta","index":{index},"delta":{{"type":"text_delta","text":{text}}}}}"#
        )
    }

    fn input(index: usize, json: &str) -> String {
        let json = serde_json::to_string(json).unwrap();
        format!(
            r#"{{"type":"content_block_delta","index":{index},"delta":{{"type":"input_json_delta","partial_json":{json}}}}}"#
        )
    }

    fn block_stop(index: usize) -> String {
        format!(r#"{{"type":"content_block_stop","index":{index}}}"#)
    }

    /// `message_delta` with this `stop_reason`, then `message_stop`.
    fn stopped(reason: &str) -> [String; 2] {
        [
            format!(
                r#"{{"type":"message_delta","delta":{{"stop_reason":"{reason}","stop_sequence":null}}}}"#
            ),
            r#"{"type":"message_stop"}"#.into(),
        ]
    }

    /// The elements [`FilterExt::json_items`] yields, and its errors.
    fn numbers(jsonl: &str) -> (Vec<u32>, Vec<Error>) {
        let items: Vec<Result<u32, Error>> = futures::executor::block_on(
            Stream::replay(jsonl).json_items().collect(),
        );
        let (ok, err): (Vec<_>, Vec<_>) =
            items.into_iter().partition(Result::is_ok);
        (
            ok.into_iter().map(Result::unwrap).collect(),
            err.into_iter().map(Result::unwrap_err).collect(),
        )
    }

    /// A call cut off at `max_tokens` is never closed on the wire, and is
    /// still an error: a list cut short must not look whole.
    #[test]
    fn json_of_a_clipped_call_is_an_error() {
        let [delta, stop] = stopped("max_tokens");
        // Cut off in the list, before it, and before any input.
        for (pieces, items) in [
            (&[r#"{"items":[1,2,"#, "3"][..], &[1, 2][..]),
            (&[r#"{"items""#], &[]),
            (&[""], &[]),
            (&[], &[]),
        ] {
            let mut events = vec![call_start(0, "{}")];
            events.extend(pieces.iter().map(|piece| input(0, piece)));
            events.extend([delta.clone(), stop.clone()]);
            let (ok, errors) = numbers(&turn(&events));
            assert_eq!(ok, items, "{pieces:?}");
            assert!(
                matches!(errors[..], [Error::JsonAssembly { index: 0, .. }]),
                "{pieces:?}: {errors:?}"
            );
        }

        // As in a text block, which is closed.
        let events = [
            text_start(0),
            text(0, r#"{"items":[1,2,3"#),
            block_stop(0),
            delta.clone(),
            stop.clone(),
        ];
        let (ok, errors) = numbers(&turn(&events));
        assert_eq!(ok, [1, 2]);
        assert!(matches!(errors[..], [Error::JsonAssembly { index: 0, .. }]));

        // The captures: the error comes before the event that ends the turn,
        // and the message still assembles.
        let captured = [
            sse_jsonl(include_str!(
                "../test/data/stop/clip_tool.sse.stream.txt"
            )),
            sse_jsonl(include_str!(
                "../test/data/stop/clip_long_tool.sse.stream.txt"
            )),
            include_str!(
                "../test/data/fields/eager_tool_clip.sse.stream.jsonl"
            )
            .to_owned(),
        ];
        for jsonl in captured {
            let events: Vec<_> = futures::executor::block_on(
                Stream::replay(&jsonl).with_json().with_message().collect(),
            );
            let error = events
                .iter()
                .position(|e| matches!(e, Err(Error::JsonAssembly { .. })))
                .expect("the clip is told");
            assert!(matches!(
                events[error + 1],
                Ok(Event::MessageDelta { .. })
            ));
            assert_eq!(events.iter().filter(|e| e.is_err()).count(), 1);
            assert!(events.iter().flatten().any(Event::is_message));
        }

        // Whole, though never closed.
        let events = [
            call_start(0, "{}"),
            input(0, r#"{"items":[1]}"#),
            delta,
            stop,
        ];
        let (ok, errors) = numbers(&turn(&events));
        assert_eq!(ok, [1]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// An `input_json_delta` and a block's start that don't parse.
    const BAD_INPUT: &str = r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":null}}"#;
    const BAD_START: &str = r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":null}}"#;

    /// A piece of the input that doesn't parse takes the call with it: what
    /// is left could be a call the model never made.
    #[test]
    fn a_lost_piece_of_input_drops_the_call() {
        let [delta, stop] = stopped("tool_use");
        let jsonl = turn(&[
            call_start(0, "{}"),
            input(0, r#"{"path":"/home/me/"#),
            BAD_INPUT.into(),
            input(0, r#"","force":true}"#),
            block_stop(0),
            delta,
            stop,
        ]);
        let events: Vec<_> = futures::executor::block_on(
            Stream::replay(&jsonl).with_message().collect(),
        );
        let errors: Vec<_> =
            events.iter().filter_map(|e| e.as_ref().err()).collect();
        let [Error::Parse { .. }, Error::MessageAssembly { message, .. }] =
            errors[..]
        else {
            panic!("{errors:?}");
        };
        assert!(message.contains("`toolu_1` of `f`"), "{message}");
        assert!(!events.iter().flatten().any(Event::is_tool_use));
        let message = assembled_from(Stream::replay(&jsonl));
        assert!(message.inner.content.is_empty());

        // An error the API sends takes the place of nothing.
        let jsonl = jsonl.replace(
            &format!("{{\"Ok\":{BAD_INPUT}}}"),
            r#"{"Err":{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}}"#,
        );
        let message = assembled_from(Stream::replay(&jsonl));
        assert_eq!(message.tool_uses().count(), 1);
    }

    /// So does an event over the size limit, after which nothing comes: it is
    /// the only error.
    #[test]
    fn a_long_event_loses_the_call_it_was_in() {
        let jsonl = turn(&[call_start(0, "{}"), input(0, r#"{"path":"#)]);
        let wire: String = jsonl
            .lines()
            .filter_map(|line| {
                line.strip_prefix(r#"{"Ok":"#)?.strip_suffix('}')
            })
            .map(|data| format!("data: {data}\n\n"))
            .collect();
        let bytes = [Ok(wire), Ok(format!("data: {}", "x".repeat(1000)))];
        let events =
            sse::Parser::with_limit(1000).events(futures::stream::iter(bytes));
        let events: Vec<_> = futures::executor::block_on(
            Stream::new(events).with_tool_use().collect(),
        );
        let errors: Vec<_> =
            events.iter().filter_map(|e| e.as_ref().err()).collect();
        let [Error::TooLong { error }] = errors[..] else {
            panic!("{errors:?}");
        };
        assert_eq!(error.limit, 1000);
        assert!(!events.iter().flatten().any(Event::is_tool_use));
    }

    /// What ends a stream is one error, whichever way it is read: that a list or
    /// a call was open then is no news.
    #[test]
    fn the_end_is_one_error() {
        const BUSY: &str = r#"{"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#;
        let list = r#"{"items":[1,2"#;
        let long = text(0, &"x".repeat(2000));
        // A connection that breaks, where nothing else ends it.
        let broke = || reqwest::Proxy::http("http://[").map(drop);
        for (events, breaks) in [
            (vec![text_start(0), text(0, list), BUSY.into()], false),
            (vec![text_start(0), text(0, list), long.clone()], false),
            (vec![text_start(0), text(0, list)], false),
            (vec![text_start(0), text(0, list)], true),
            (
                vec![call_start(0, "{}"), input(0, list), BUSY.into()],
                false,
            ),
            (vec![call_start(0, "{}"), input(0, list), long], false),
            (vec![call_start(0, "{}"), input(0, list)], false),
            (vec![call_start(0, "{}"), input(0, list)], true),
        ] {
            let wire: Vec<_> = turn(&events)
                .lines()
                .filter_map(|line| {
                    line.strip_prefix(r#"{"Ok":"#)?.strip_suffix('}')
                })
                .map(|data| format!("data: {data}\n\n"))
                .collect();
            let stream = || {
                let end = breaks.then(|| Err(broke().unwrap_err()));
                let bytes: Vec<_> =
                    wire.iter().cloned().map(Ok).chain(end).collect();
                let bytes = futures::stream::iter(bytes);
                Stream::new(sse::Parser::with_limit(1000).events(bytes))
            };
            let errors = |items: Vec<Result<Event, Error>>| {
                let is_last = items.last().is_some_and(Result::is_err);
                (items.iter().filter(|e| e.is_err()).count(), is_last)
            };
            use futures::executor::block_on;
            for (by, items) in [
                ("nothing", block_on(stream().collect())),
                ("with_json", block_on(stream().with_json().collect())),
                (
                    "with_tool_use",
                    block_on(stream().with_tool_use().collect()),
                ),
                ("with_message", block_on(stream().with_message().collect())),
                (
                    "both",
                    block_on(stream().with_json().with_message().collect()),
                ),
            ] {
                assert_eq!(errors(items), (1, true), "{by}: {events:?}");
            }
        }

        // A broken connection after which something comes, as a byte stream of
        // your own can have it, lost a piece: that is said too.
        let (before, after) = (
            turn(&[call_start(0, "{}"), input(0, list)]),
            [input(0, "3]}"), block_stop(0)],
        );
        let data = |line: &str| {
            let data = line.strip_prefix(r#"{"Ok":"#).unwrap_or(line);
            format!("data: {}\n\n", data.strip_suffix('}').unwrap())
        };
        let wire: Vec<_> = before.lines().map(data).collect();
        let after = after.map(|event| format!("data: {event}\n\n"));
        let stream = || {
            let before = wire.iter().cloned().map(Ok);
            let end = std::iter::once(Err(broke().unwrap_err()));
            let after = after.iter().cloned().map(Ok);
            let bytes: Vec<_> = before.chain(end).chain(after).collect();
            Stream::new(sse::events(futures::stream::iter(bytes)))
        };
        let shown = |items: Vec<Result<Event, Error>>| -> Vec<String> {
            let errors = items.into_iter().filter_map(Result::err);
            errors.map(|error| error.to_string()).collect()
        };
        use futures::executor::block_on;
        for errors in [
            shown(block_on(stream().with_json().collect())),
            shown(block_on(stream().with_tool_use().collect())),
            shown(block_on(stream().with_message().collect())),
        ] {
            assert!(errors[0].starts_with("HTTP error"), "{errors:?}");
            assert!(errors[1].contains("was lost inside"), "{errors:?}");
        }

        // An error of the API's that something follows ends nothing.
        let events = [text_start(0), text(0, list), BUSY.into(), block_stop(0)];
        let (ok, errors) = numbers(&turn(&events));
        assert_eq!(ok, [1]);
        assert!(
            matches!(
                errors[..],
                [Error::Anthropic { .. }, Error::JsonAssembly { .. }]
            ),
            "{errors:?}"
        );
    }

    /// A block whose start is lost is one error, be it the first or a call; and
    /// so is a message whose start is.
    #[test]
    fn a_lost_start_is_one_error() {
        let assembly = |jsonl: &str| {
            let events: Vec<_> = futures::executor::block_on(
                Stream::replay(jsonl).with_message().collect(),
            );
            let errors = events.into_iter().filter_map(Result::err);
            errors
                .filter(|error| !matches!(error, Error::Parse { .. }))
                .map(|error| error.to_string())
                .collect::<Vec<_>>()
        };
        let [delta, stop] = stopped("tool_use");
        let block = |pieces: [String; 2]| {
            let [a, b] = pieces;
            let more = [delta.clone(), stop.clone()];
            let mut events = vec![BAD_START.into(), a, b.clone(), b];
            events.push(block_stop(1));
            events.extend(more);
            turn(&events)
        };

        let text = assembly(&block([text(1, "A"), text(1, "B")]));
        assert_eq!(text.len(), 1, "{text:?}");
        assert!(text[0].contains("block 1, which never started"), "{text:?}");

        let call = block([input(1, r#"{"items":[1"#), input(1, ",2")]);
        let errors = assembly(&call);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("call in block 1"), "{errors:?}");
        let (ok, errors) = numbers(&call);
        assert!(ok.is_empty());
        assert!(
            matches!(
                errors[..],
                [Error::Parse { .. }, Error::JsonAssembly { index: 1, .. }]
            ),
            "{errors:?}"
        );

        let whole = turn(&[
            text_start(0),
            self::text(0, "A"),
            self::text(0, "B"),
            block_stop(0),
            delta,
            stop,
        ]);
        let (_, headless) = whole.split_once('\n').unwrap();
        let errors = assembly(headless);
        assert_eq!(errors.len(), 1, "{errors:?}");
        // The next message is another.
        let errors = assembly(&format!("{headless}\n{whole}\n{headless}"));
        assert_eq!(errors.len(), 2, "{errors:?}");
    }

    /// A new message counts its blocks from 0 again: what is known of the last
    /// one's is not of its.
    #[test]
    fn a_new_message_has_its_own_blocks() {
        // Neither ends: the stream goes from one to the next.
        let first = turn(&[text_start(0), text(0, "A"), text(1, "B")]);
        let second = turn(&[text(1, "C"), text_start(0), text(0, "D")]);
        let lost_first = turn(&[text(0, "E")]);
        let jsonl = [first, second, lost_first].concat();
        let mut message = None;
        let events: Vec<_> = futures::executor::block_on(
            Stream::replay(&jsonl)
                .with_message_ip(&mut message)
                .collect(),
        );
        let errors: Vec<_> = events
            .into_iter()
            .filter_map(Result::err)
            .map(|error| error.to_string())
            .collect();
        let [b, c, e, unfinished] = &errors[..] else {
            panic!("{errors:?}");
        };
        assert!(b.contains("block 1, which never started"), "{b}");
        // Said again, as it is another block 1.
        assert!(c.contains("block 1, which never started"), "{c}");
        assert!(e.contains("block 0, which never started"), "{e}");
        assert!(unfinished.contains("cut short"), "{unfinished}");
        assert!(message.unwrap().inner.content.is_empty());
    }

    /// The adapters don't know the request, and so not its secrets. Whatever a
    /// server quotes the key in, no error of theirs, of a prompt's or of a
    /// message's shows it.
    #[test]
    fn no_error_of_assembly_shows_the_content() {
        use crate::prompt::{ApplyEventError, ExtendError, TurnOrderError};
        use futures::executor::block_on;

        // Made up.
        const KEY: &str = "sk-ant-api03-Zq7Xw2Vb9Nm4Kj6Hg8Fd3Sa5Po1Iu0Yt";
        let call = |kind: &str| {
            format!(
                r#"{{"type":"content_block_start","index":0,"content_block":{{"type":"{kind}","id":"{KEY}","name":"{KEY}","input":{{}}}}}}"#
            )
        };
        let unknown = |delta: &str| {
            format!(
                r#"{{"type":"content_block_delta","index":0,"delta":{delta}}}"#
            )
        };
        let odd = unknown(&format!(r#"{{"type":"{KEY}","x":"{KEY}"}}"#));
        let signature = unknown(&format!(
            r#"{{"type":"signature_delta","signature":"{KEY}"}}"#
        ));
        let key_json = format!(r#"["{KEY}", 1]"#);
        let [stop_delta, stop] = stopped(KEY);
        let streams: Vec<Vec<String>> = vec![
            // What the fuzzer found: text for a call.
            vec![call("server_tool_use"), block_stop(0), text(0, KEY)],
            vec![call("tool_use"), text(0, KEY), block_stop(0)],
            vec![call("tool_use"), odd.clone(), block_stop(0)],
            vec![call("tool_use"), input(0, KEY), block_stop(0)],
            vec![call("tool_use"), BAD_INPUT.into(), block_stop(0)],
            vec![call("tool_use"), input(0, &"[".repeat(120)), block_stop(0)],
            vec![text_start(0), text(0, &key_json), signature.clone()],
            vec![text_start(0), input(0, KEY), odd.clone()],
            vec![text_start(0), text(0, &format!(r#"["{KEY}" {KEY}]"#))],
            vec![text(0, KEY), input(1, KEY), signature],
            vec![format!(r#"{{"type":"{KEY}"}}"#)],
            vec![
                format!(
                    r#"{{"type":"content_block_start","index":0,"content_block":{{"type":"{KEY}","text":"{KEY}"}}}}"#
                ),
                odd,
            ],
            vec![stop_delta, stop],
        ];

        let mut shown = vec![];
        let mut show = |error: Error| {
            shown.push(format!("{error} {error:?} {error:#?}"));
            shown.push(serde_json::to_string(&error).unwrap());
        };
        let mut others = vec![];
        for events in &streams {
            let jsonl = turn(events);
            // And without the start of the message.
            let (_, headless) = jsonl.split_once('\n').unwrap();
            for jsonl in [&jsonl, headless] {
                let stream = || Stream::replay(jsonl);
                let errors = |items: Vec<Result<Event, Error>>| {
                    items.into_iter().filter_map(Result::err)
                };
                errors(block_on(stream().with_json().collect()))
                    .chain(errors(block_on(stream().with_tool_use().collect())))
                    .chain(errors(block_on(stream().with_message().collect())))
                    .chain(errors(block_on(stream().deny_unknown().collect())))
                    .chain(
                        block_on(
                            stream().json_items::<u8>().collect::<Vec<_>>(),
                        )
                        .into_iter()
                        .filter_map(Result::err),
                    )
                    .for_each(&mut show);
                let mut prompt = Prompt::user("Hi!");
                for stream in [
                    block_on(prompt.clone().extend(stream())).map(drop),
                    block_on(prompt.extend(stream().with_tool_use())).map(drop),
                ] {
                    if let Err(error) = stream {
                        others.push(format!("{error} {error:?}"));
                    }
                }
            }
        }

        // By hand, what no stream above ends in.
        let delta = || Delta::Text { text: KEY.into() };
        let event = || Event::ContentBlockDelta {
            index: 0,
            delta: delta(),
            replayed: None,
        };
        let message = || Message::from((Role::Assistant, KEY.to_owned()));
        for error in [
            ApplyEventError::EmptyPrompt { event: event() },
            ApplyEventError::NoBlock { event: event() },
            ApplyEventError::UnexpectedIndex {
                event: event(),
                actual: 1,
                max: 0,
            },
            DeltaError::NoBlock { delta: delta() }.into(),
            TurnOrderError::UnansweredToolUse {
                message: message(),
                unanswered: vec![KEY.into()],
            }
            .into(),
            TurnOrderError::Unassembled {
                message: message(),
                kind: KEY.into(),
            }
            .into(),
            TurnOrderError::RepeatedToolResult {
                message: message(),
                tool_use_id: KEY.into(),
            }
            .into(),
        ] {
            others.push(format!("{error} {error:?}"));
            let error = ExtendError::from(error);
            others.push(format!("{error} {error:?}"));
        }
        let mut call = Block::ToolUse {
            call: tool::Use::new("f", serde_json::json!({"a": KEY})),
        };
        for json in [KEY, "[1]"] {
            let delta = Delta::Json {
                partial_json: json.into(),
            };
            let error = call.merge_deltas([delta]).unwrap_err();
            others.push(format!("{error} {error:?}"));
        }

        shown.extend(others);
        assert!(shown.len() > 100, "{}", shown.len());
        for text in &shown {
            assert!(!text.contains("Zq7Xw2Vb"), "{text}");
        }
        // The kinds are there.
        for says in [
            "`Delta::Text` cannot be applied to `Block::ServerToolUse`",
            "the call `[45 bytes]` of `[45 bytes]`",
            r#""delta":"Delta::Other""#,
            "invalid type: string \"[45 bytes]\", expected u8",
            "unknown content block `[45 bytes]`",
        ] {
            assert!(shown.iter().any(|text| text.contains(says)), "{says}");
        }
    }

    /// The payload that an error shows is without the request's secrets.
    #[cfg(feature = "client")]
    #[test]
    fn an_error_shows_no_secret_of_the_request() {
        let payload = r#"{"type":"ping?","got":{"authorization_token":"abc"}"#;
        let items: Vec<_> =
            futures::executor::block_on(Stream::replay(payload).collect());
        let Some(Err(Error::Parse { event, .. })) = items.first() else {
            panic!("{items:?}");
        };
        assert!(event.data.contains("authorization_token"));
        assert!(!event.data.contains("abc"), "{event:?}");
    }

    /// The same for the elements of a list: what follows a lost piece isn't
    /// scanned, which is said.
    #[test]
    fn a_lost_piece_of_json_ends_the_scan() {
        let [delta, stop] = stopped("tool_use");
        let jsonl = turn(&[
            call_start(0, "{}"),
            input(0, r#"{"items":[1,2"#),
            BAD_INPUT.into(),
            input(0, r#"3,4]}"#),
            block_stop(0),
            delta,
            stop,
        ]);
        let (ok, errors) = numbers(&jsonl);
        assert_eq!(ok, [1]);
        assert!(
            matches!(
                errors[..],
                [Error::Parse { .. }, Error::JsonAssembly { index: 0, .. }]
            ),
            "{errors:?}"
        );
    }

    /// The deltas of a block whose start was lost don't end up in the block
    /// before it. Said once.
    #[test]
    fn a_delta_for_another_block_is_refused() {
        let [delta, stop] = stopped("end_turn");
        let jsonl = turn(&[
            text_start(0),
            text(0, "A"),
            block_stop(0),
            BAD_START.into(),
            text(1, "B"),
            text(1, "C"),
            r#"{"type":"content_block_stop","index":1,"incomplete":true}"#
                .into(),
            text_start(2),
            text(2, "D"),
            block_stop(2),
            delta,
            stop,
        ]);
        let events: Vec<_> = futures::executor::block_on(
            Stream::replay(&jsonl).with_message().collect(),
        );
        let errors: Vec<_> =
            events.iter().filter_map(|e| e.as_ref().err()).collect();
        assert!(
            matches!(
                errors[..],
                [
                    Error::Parse { .. },
                    Error::MessageAssembly { delta: Some(_), .. }
                ]
            ),
            "{errors:?}"
        );
        let message = assembled_from(Stream::replay(&jsonl));
        let texts: Vec<_> = message
            .inner
            .content
            .iter()
            .map(|block| block.to_string())
            .collect();
        assert_eq!(texts, ["A", "D"]);
    }

    /// A stream that ends before `message_stop` ends in an error, whichever
    /// way it is read, and the recording is closed by then.
    #[test]
    fn an_early_end_is_an_error() {
        use futures::executor::block_on;

        let [delta, stop] = stopped("end_turn");
        let whole =
            [text_start(0), text(0, "half"), block_stop(0), delta, stop];
        let jsonl = turn(&whole);
        assert_eq!(
            block_on(Stream::replay(&jsonl).text().try_collect::<String>())
                .unwrap(),
            "half"
        );

        // Cut anywhere, before the first event included.
        let lines: Vec<&str> = jsonl.lines().collect();
        for n in 0..lines.len() {
            let cut = lines[..n].join("\n");
            let events: Vec<_> = block_on(Stream::replay(&cut).collect());
            assert_eq!(events.len(), n + 1);
            assert!(matches!(events[n], Err(Error::Unfinished)), "{events:?}");
            assert!(events[..n].iter().all(Result::is_ok));
            let text =
                block_on(Stream::replay(&cut).text().try_collect::<String>());
            assert!(matches!(text, Err(Error::Unfinished)), "{text:?}");
            let deltas =
                block_on(Stream::replay(&cut).deltas().collect::<Vec<_>>());
            assert!(matches!(deltas.last(), Some(Err(Error::Unfinished))));
        }

        // An error at the end says so itself.
        let failed = format!(
            "{}\n{}",
            lines[..3].join("\n"),
            r#"{"Err":{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}}"#
        );
        let events: Vec<_> = block_on(Stream::replay(&failed).collect());
        assert_eq!(events.len(), 4);
        assert!(matches!(events[3], Err(Error::Anthropic { .. })));

        // Through `json_items`, one error is enough.
        let list = turn(&[text_start(0), text(0, r#"{"items":[1,2,"#)]);
        let (ok, errors) = numbers(&list);
        assert_eq!(ok, [1, 2]);
        assert!(matches!(errors[..], [Error::Unfinished]), "{errors:?}");
    }

    /// Every stop that clips a turn explains a call left open, not
    /// `max_tokens` alone. Synthetic: no capture has the others in a call.
    #[test]
    fn every_clip_keeps_the_open_call() {
        for reason in [
            "max_tokens",
            "model_context_window_exceeded",
            "server_timeout",
        ] {
            let [delta, stop] = stopped(reason);
            let message = assembled_from(Stream::replay(&turn(&[
                call_start(0, "{}"),
                input(0, r#"{"path":"a""#),
                delta,
                stop,
            ])));
            assert_eq!(message.disposition(), response::Disposition::Clipped);
            assert_eq!(message.tool_uses().count(), 0, "{reason}");
            let [Block::ToolUse { call }] = &message.inner.content[..] else {
                panic!("{reason}: {:?}", message.inner.content);
            };
            assert_eq!(call.input["path"], "a");
        }
    }

    /// What a scan yields doesn't depend on how the text was split: the
    /// elements before a bad one come first.
    #[test]
    fn elements_before_a_bad_one_are_kept() {
        let [delta, stop] = stopped("end_turn");
        for pieces in [&["[1,2,x,4]"][..], &["[1,", "2,", "x,4]"]] {
            let mut events = vec![text_start(0)];
            events.extend(pieces.iter().map(|piece| text(0, piece)));
            events.extend([block_stop(0), delta.clone(), stop.clone()]);
            let (ok, errors) = numbers(&turn(&events));
            assert_eq!(ok, [1, 2], "{pieces:?}");
            assert!(
                matches!(errors[..], [Error::JsonAssembly { index: 0, .. }]),
                "{errors:?}"
            );
        }
    }

    /// A string, object or array is yielded with its own closing byte; a
    /// number or literal only when a delimiter shows that it has ended.
    #[test]
    fn test_array_scanner_yields_at_the_closing_byte() {
        let mut scanner = ArrayScanner::default();
        for (chunk, element) in [
            (r#"{"items":[{"n":[1]"#, None),
            ("}", Some(r#"{"n":[1]}"#)),
            (" ,", None),
            (r#""a"#, None),
            (r#"""#, Some(r#""a""#)),
            (",[2", None),
            ("]", Some("[2]")),
            (",1", None),
            ("0", None),
            (",", Some("10")),
            ("true", None),
            ("\n", None),
            ("]}", Some("true")),
        ] {
            let element: Vec<serde_json::Value> = element
                .map(|json| serde_json::from_str(json).unwrap())
                .into_iter()
                .collect();
            assert_eq!(fed(&mut scanner, chunk), element, "{chunk}");
        }
        assert!(!scanner.is_truncated());

        // Something between an element and its comma is still an error.
        for json in [r#"[{"a":1}{"b":2}]"#, r#"["a"b,"c"]"#, "[[1] 2]"] {
            let mut scanner = ArrayScanner::default();
            let out = scanner.feed(json);
            assert_eq!(out.len(), 2, "{json}: {out:?}");
            assert!(out[1].is_err(), "{json}");
        }
    }

    /// A call can arrive whole in its start, as in `ptc.sse.stream.jsonl`:
    /// its elements are yielded all the same. Deltas replace that input.
    #[test]
    fn json_of_a_call_whole_at_its_start_is_scanned() {
        let [delta, stop] = stopped("tool_use");
        let start = call_start(0, r#"{"items":[1,2]}"#);
        for (pieces, items) in [
            (&[][..], &[1, 2][..]),
            (&[""], &[1, 2]),
            (&[r#"{"items":[3]}"#], &[3]),
        ] {
            let mut events = vec![start.clone()];
            events.extend(pieces.iter().map(|piece| input(0, piece)));
            events.extend([block_stop(0), delta.clone(), stop.clone()]);
            let (ok, errors) = numbers(&turn(&events));
            assert_eq!(ok, items, "{pieces:?}");
            assert!(errors.is_empty(), "{errors:?}");
        }

        // A call with no arguments is no error either.
        let events = [call_start(0, "{}"), block_stop(0), delta, stop];
        let (ok, errors) = numbers(&turn(&events));
        assert!(ok.is_empty() && errors.is_empty(), "{errors:?}");
    }

    /// A writer with no room left ends the recording, not the stream.
    #[test]
    fn a_full_writer_stops_the_recording_only() {
        let (done, finished) = std::sync::mpsc::channel();
        // In a thread, as the bug was to never return.
        std::thread::spawn(move || {
            let full = futures::io::Cursor::new(vec![0; 16].into_boxed_slice());
            let fixture = include_str!("../test/data/text.sse.stream.jsonl");
            let events: Vec<_> = futures::executor::block_on(
                Stream::replay(fixture).record(full).collect(),
            );
            done.send((events.len(), fixture.lines().count())).unwrap();
        });
        let (events, lines) = finished
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the stream ends");
        assert_eq!(events, lines);
    }

    /// An event sent as several `data:` lines is recorded as one line, and
    /// replays as it was received: a newline in a string is an error in both.
    #[test]
    fn a_payload_of_several_lines_is_recorded_as_one() {
        for (data, parses) in [
            ("{\n\"type\":\n\"ping\"\n}", true),
            ("{\"type\":\"pi\nng\"}", false),
        ] {
            let live = Stream::new(futures::stream::iter([Ok(sse::Event {
                data: data.into(),
                ..Default::default()
            })]));
            let sink = SharedBuf::default();
            let events: Vec<_> = futures::executor::block_on(
                live.record(sink.clone()).collect(),
            );
            assert_eq!(events[0].is_ok(), parses);

            let recording =
                String::from_utf8(sink.0.lock().unwrap().0.clone()).unwrap();
            assert_eq!(recording.lines().count(), 1, "{recording:?}");
            let again: Vec<_> = futures::executor::block_on(
                Stream::replay(&recording).collect(),
            );
            assert_eq!(again.len(), events.len());
            assert_eq!(again[0].is_ok(), parses, "{again:?}");
        }
    }

    /// Assembling takes the stop of a call, which its event stands in for,
    /// and of no other block.
    #[test]
    fn other_blocks_keep_their_stops() {
        let [delta, stop] = stopped("tool_use");
        let jsonl = turn(&[
            text_start(0),
            text(0, "Hi"),
            block_stop(0),
            call_start(1, "{}"),
            input(1, "{}"),
            block_stop(1),
            text_start(2),
            block_stop(2),
            delta,
            stop,
        ]);
        let stops = |events: Vec<Event>| -> Vec<usize> {
            events
                .into_iter()
                .filter_map(|event| match event {
                    Event::ContentBlockStop { index, .. } => Some(index),
                    _ => None,
                })
                .collect()
        };
        let shown = Stream::replay(&jsonl).with_tool_use().try_collect();
        let shown = futures::executor::block_on(shown).unwrap();
        assert_eq!(stops(shown), [0, 2]);
        let whole = Stream::replay(&jsonl).with_message().try_collect();
        let whole = futures::executor::block_on(whole).unwrap();
        assert_eq!(stops(whole), [0, 2]);

        // A prompt takes them too.
        let mut prompt = Prompt::user("Go.");
        let events = Stream::replay(&jsonl).with_tool_use();
        futures::executor::block_on(prompt.extend(events)).unwrap();
        assert_eq!(prompt.messages[1].content.len(), 3);
    }
}
