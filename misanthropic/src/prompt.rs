//! [Anthropic Messages API] `Request` type. We call it [`Prompt`] since in
//! actual usage this makes the code more readable.
//!
//! [Anthropic Messages API]: <https://docs.anthropic.com/en/api/messages>

use std::{borrow::Cow, collections::BTreeMap, num::NonZeroU16, vec};

use crate::{
    model,
    stream::{self, DeltaError},
    tool::{self, CustomMethodDef},
    utils::{cold_path, debug_by_display, name, names},
};
use message::{CacheControl, Content};

use futures::TryStreamExt;
use serde::{Deserialize, Serialize};

pub mod citation;
pub use citation::Citation;

pub mod message;
pub use message::{
    AssistantMessage, ClearAt, Message, MessageOutputConfig, RoleMessage,
    SystemMessage, UserMessage, WrongRole,
};

mod browser_state;

pub mod thinking;
pub use thinking::Display as ThinkingDisplay;
pub use thinking::{BlockBinding, PrefixMismatchBehavior, Thinking};

pub mod cached;
pub use cached::CachedPrompt;

pub mod container;
pub use container::{Container, Skill, SkillSource};

pub mod diagnostics;
pub use diagnostics::Diagnostics;
pub mod thread;
pub use thread::{Thread, ThreadId};

pub mod output;
pub use output::{
    Effort, Items, JsonSchemaFormat, OutputConfig, OutputFormat, TaskBudget,
};

pub mod fallback;
pub use fallback::{
    Fallback, FallbackCredit, FallbackInfo, FallbackTrigger, Fallbacks,
    RedemptionMode,
};

pub mod resumption;
pub use resumption::{Resumption, ResumptionToken};
pub mod context;
pub use context::{
    ClearThinking, ClearToolUses, Compact, Compaction, ContextEdit,
    ContextManagement,
};

pub mod tool_change;
pub use tool_change::{ToolChange, ToolOffer, ToolTarget};

pub mod index;
pub use index::{BlockIndex, Index, IndexMut, IndexRef, MethodIndex};

mod breakpoint;
use breakpoint::Plan;
pub use breakpoint::{Breakpoint, CacheError};

/// Maximum `cache_control` markers Anthropic accepts in a single request:
/// one per marked block across `tools` + `system` + `messages`, plus the
/// top-level automatic slot ([`Prompt::cache_control`]) when set, even if
/// the last block is marked too. A fifth is a 400 ("A maximum of 4 blocks
/// with cache_control may be provided. Found 5."), not a silent drop —
/// probed against `count_tokens` on 2026-09-30. See
/// <https://docs.anthropic.com/en/docs/build-with-claude/prompt-caching#cache-limitations>.
const MAX_CACHE_CONTROLS_PER_REQUEST: usize = 4;

/// Request for the [Anthropic Messages API].
///
/// Like the API, deserializing requires `model`, `messages` and `max_tokens`
/// (a missing one is a `missing field` error); every other field defaults.
/// [`Prompt::default`] still fills all three for builder use.
///
/// `#[non_exhaustive]`, as the API keeps adding fields: start from
/// [`Prompt::default`] or [`Prompt::user`]. Every field has a builder method,
/// and is public, so one of a `mut` prompt can be set too.
///
/// [Anthropic Messages API]: <https://docs.anthropic.com/en/api/messages>
#[derive(Serialize, Deserialize, Clone)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Prompt {
    /// [`Model`](model::Model) to use for inference.
    pub model: model::Model,
    /// Input [`prompt::message`]s. If this ends with an [`Assistant`]
    /// [`Message`], the model continues that message (prefill), which newer
    /// models refuse with a 400. Otherwise a new [`Assistant`] [`Message`]
    /// will be generated.
    ///
    /// See [Anthropic docs] for more information.
    ///
    /// [`Assistant`]: crate::prompt::message::Role::Assistant
    /// [`prompt::message`]: crate::prompt::message
    /// [Anthropic docs]: <https://docs.anthropic.com/en/api/messages>
    pub messages: Vec<Message>,
    /// Max tokens to generate. See Anthropic [docs] for the maximum number of
    /// tokens for each model. 4096 in [`Prompt::default`].
    ///
    /// Zero is a cache pre-warm, not an error: the API answers with an empty
    /// message ([`is_prewarm`]) and bills the input. Get such a request from
    /// [`Self::prewarm`].
    ///
    /// [`is_prewarm`]: crate::response::Message::is_prewarm
    /// [docs]: <https://docs.anthropic.com/en/docs/about-claude/models>
    pub max_tokens: u32,
    /// Optional info about the request, for example, `user_id` to help
    /// Anthropic detect and prevent abuse. Do not use PII here (email, phone).
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub metadata: serde_json::Map<String, serde_json::Value>,
    /// Optional stop sequences. If the model generates any of these sequences,
    /// the completion will stop with [`StopReason::StopSequence`] — even
    /// mid tool call, cutting its input short (so the call is never
    /// dispatchable; see [`Disposition::Done`]). The API rejects a
    /// whitespace-only sequence (e.g. `"\n"`) with a 400.
    ///
    /// [`StopReason::StopSequence`]: crate::response::StopReason::StopSequence
    /// [`Disposition::Done`]: crate::response::Disposition::Done
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_sequences: Option<Vec<Cow<'static, str>>>,
    /// If `true`, the response will be a stream of [`Event`]s. If `false`, the
    /// response will be a single [`response::Message`].
    ///
    /// [`Event`]: crate::stream::Event
    /// [`response::Message`]: crate::response::Message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
    /// System prompt as [`Content`].
    ///
    /// [`Content`]: message::Content
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<message::Content>,
    /// Temperature for sampling. Must be between 0 and 1. Higher values mean
    /// more randomness. Note that 0.0 is not fully deterministic.
    ///
    /// Mostly for other servers that speak this API: Claude 4.7 and later
    /// accept only the default, and API version [`2026-10-21`] rejects it on
    /// every model. See [`ApiVersion`].
    ///
    /// [`2026-10-21`]: <https://platform.claude.com/docs/en/api/migration-2026-10-21>
    /// [`ApiVersion`]: crate::ApiVersion
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "as_set"
    )]
    pub temperature: Option<f32>,
    /// [`tool::Choice`] for the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<tool::Choice>,
    /// Tool definitions for the model — the [`CustomMethodDef`]s you execute
    /// and [`ServerMethodDef`]s the API runs, intermixed via [`MethodDef`].
    ///
    /// [`ServerMethodDef`]: crate::tool::ServerMethodDef
    /// [`CustomMethodDef`]: crate::tool::CustomMethodDef
    /// [`MethodDef`]: crate::tool::MethodDef
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<tool::MethodDef>>,
    /// Remote MCP servers for the API to connect to. Each needs one
    /// [`McpToolset`](tool::McpToolset) in [`tools`](Self#structfield.tools).
    /// See [`McpServer`](tool::McpServer), also on what serializing a
    /// [`Prompt`] does with their tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<tool::McpServer>>,
    /// Top K tokens to consider for each token. Current Claude models and the
    /// latest API version reject it, as they do
    /// [`temperature`](Self#structfield.temperature).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<NonZeroU16>,
    /// Top P nucleus sampling. The probabilities of each token are added in
    /// order from most to least likely until the probability mass exceeds
    /// `top_p`. A token is then sampled from this reduced distribution.
    ///
    /// This is a float between 0 and 1 where higher values mean more
    /// randomness. Current Claude models and the latest API version reject
    /// it, as they do [`temperature`](Self#structfield.temperature).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "as_set"
    )]
    pub top_p: Option<f32>,
    /// Extended thinking, on Sonnet 3.7 and later. Use [`Thinking::adaptive`]
    /// on current models. Don't ask for reasoning in the reply instead, in
    /// `<thinking>` tags say: current models may decline that, with the
    /// [`Refusal`](crate::response::StopReason::Refusal) category
    /// `reasoning_extraction`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<Thinking>,
    /// Structured output, [`Effort`] and [`TaskBudget`]. With an
    /// [`OutputConfig::format`], the response is constrained by grammar-based
    /// decoding to a single [`Text`] [`Block`] whose body matches the
    /// configured schema.
    ///
    /// Changing [`OutputConfig::format`] invalidates the [prompt cache] for the
    /// conversation thread. A format is incompatible with message prefilling
    /// and [`citations`], and combinable with [`strict`] [tool use],
    /// [streaming], and [batching]. A [`Refusal`] [`StopReason`] can occur here
    /// when the model declines to produce structured output.
    ///
    /// [`Text`]: crate::prompt::message::Block::Text
    /// [`Block`]: crate::prompt::message::Block
    /// [`strict`]: crate::tool::CustomMethodDef::strict
    /// [`Refusal`]: crate::response::StopReason::Refusal
    /// [`StopReason`]: crate::response::StopReason
    /// [`citations`]: <https://docs.anthropic.com/en/docs/build-with-claude/citations>
    /// [tool use]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/strict-tool-use>
    /// [streaming]: <https://docs.anthropic.com/en/docs/build-with-claude/streaming>
    /// [batching]: <https://docs.anthropic.com/en/docs/build-with-claude/batch-processing>
    /// [prompt cache]: <https://docs.anthropic.com/en/docs/build-with-claude/prompt-caching>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_config: Option<OutputConfig>,
    /// Capacity tier for the request. See [`ServiceTier`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<ServiceTier>,
    /// Geographic region constraint for inference. See [`InferenceGeo`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_geo: Option<InferenceGeo>,
    /// Who pays for the request; your organization when `None`. See
    /// [`BillingPolicy`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_policy: Option<BillingPolicy>,
    /// Code execution [`Container`] to reuse, and the [`Skill`]s to load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<Container>,
    /// Inference [`Speed`]: opt in to [fast mode](Speed::Fast).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<Speed>,
    /// Ask why the prompt cache missed. See [`Diagnostics`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Diagnostics>,
    /// Automatic prompt caching. When set, the API places a cache breakpoint
    /// on the *last cacheable block* of this request, server-side, at request
    /// time. Unlike [`Self::cache`] — which stamps a marker on whatever block
    /// is last *when called* — this tracks the end of the prompt as a
    /// conversation grows, so every request caches its full prefix with no
    /// client-side marker management. Counts toward the API's 4-breakpoint
    /// budget. Set with [`Self::auto_cache`] / [`Self::auto_cache_1h`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<message::CacheControl>,
    /// Models to retry on, server-side, when [`Self::model`] refuses. See
    /// [`Fallbacks`]. Needs [`Beta::ServerSideFallback`].
    ///
    /// [`Beta::ServerSideFallback`]: crate::Beta::ServerSideFallback
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallbacks: Option<Fallbacks>,
    /// The token of the refusal this request retries on another model. See
    /// [`FallbackCredit`]. Needs [`Beta::FallbackCredit`].
    ///
    /// [`Beta::FallbackCredit`]: crate::Beta::FallbackCredit
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_credit_token: Option<FallbackCredit>,
    /// Whether a turn cut off by a limit can be resumed. See
    /// [`Self::resumable`]. Needs [`Beta::Resumption`].
    ///
    /// [`Beta::Resumption`]: crate::Beta::Resumption
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumption: Option<Resumption>,
    /// Minutes the server works on the request before it times out, from 15
    /// to 60 (the default): [`StopReason::ServerTimeout`] when resumable,
    /// else an error. Needs [`Beta::Resumption`].
    ///
    /// [`StopReason::ServerTimeout`]: crate::response::StopReason::ServerTimeout
    /// [`Beta::Resumption`]: crate::Beta::Resumption
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_timeout_minutes: Option<u8>,
    /// Edits the API applies to the conversation as it reads the request:
    /// clearing old tool results or thinking, or compacting at a threshold.
    /// See [`ContextManagement`] and [`Self::add_context_edit`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_management: Option<ContextManagement>,
    /// Ask for a summary of [`messages`](Self::messages) instead of a reply.
    /// See [`Compaction`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<Compaction>,
    /// Keep the conversation on the server as a [message thread]. Rather
    /// than set this, get the request from [`Self::on_thread`].
    ///
    /// [message thread]: <https://platform.claude.com/docs/en/build-with-claude/message-threads>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Thread>,
}

/// Serialize an `f32` as the decimal it was set to. In a
/// [`serde_json::Value`], which is what the client sends, one that is only
/// widened has digits no one set: `0.7` is `0.699999988079071`.
fn as_set<S>(
    number: &Option<f32>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    number
        .map(|n| n.to_string().parse::<f64>().unwrap_or(n.into()))
        .serialize(serializer)
}

impl std::fmt::Debug for Prompt {
    /// The debug repr of a [`Prompt`] hides the `messages` (the chat history)
    /// — only their count is shown. Two reasons: it's the field most likely to
    /// carry user data into logs, and dumping a full conversation is *huge*.
    /// Every other field is request configuration and is shown in full, but
    /// for the secrets of an [`McpServer`](tool::McpServer).
    ///
    /// `metadata` is shown too, so don't put PII there. If you do, somewhere in
    /// your design you've made a mistake. Rethink your design.
    ///
    /// Fields are listed in declaration order so this stays easy to reconcile
    /// against the struct when new ones are added.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Prompt")
            .field("model", &self.model)
            .field(
                "messages",
                &format_args!("<{} hidden>", self.messages.len()),
            )
            .field("max_tokens", &self.max_tokens)
            .field("metadata", &self.metadata)
            .field("stop_sequences", &self.stop_sequences)
            .field("stream", &self.stream)
            .field("system", &self.system)
            .field("temperature", &self.temperature)
            .field("tool_choice", &self.tool_choice)
            .field("tools", &self.tools)
            .field("mcp_servers", &self.mcp_servers)
            .field("top_k", &self.top_k)
            .field("top_p", &self.top_p)
            .field("thinking", &self.thinking)
            .field("output_config", &self.output_config)
            .field("service_tier", &self.service_tier)
            .field("inference_geo", &self.inference_geo)
            .field("billing_policy", &self.billing_policy)
            .field("container", &self.container)
            .field("cache_control", &self.cache_control)
            .field("speed", &self.speed)
            .field("diagnostics", &self.diagnostics)
            .field("fallbacks", &self.fallbacks)
            .field("fallback_credit_token", &self.fallback_credit_token)
            .field("resumption", &self.resumption)
            .field("server_timeout_minutes", &self.server_timeout_minutes)
            .field("context_management", &self.context_management)
            .field("compaction", &self.compaction)
            .field("thread", &self.thread)
            .finish()
    }
}

impl Default for Prompt {
    fn default() -> Self {
        Self {
            max_tokens: 4096,
            messages: Default::default(),
            metadata: Default::default(),
            model: Default::default(),
            stop_sequences: Default::default(),
            stream: Default::default(),
            system: Default::default(),
            temperature: Default::default(),
            tool_choice: Default::default(),
            tools: Default::default(),
            mcp_servers: Default::default(),
            top_k: Default::default(),
            top_p: Default::default(),
            thinking: Default::default(),
            output_config: Default::default(),
            service_tier: Default::default(),
            inference_geo: Default::default(),
            billing_policy: Default::default(),
            container: Default::default(),
            speed: Default::default(),
            diagnostics: Default::default(),
            cache_control: Default::default(),
            fallbacks: Default::default(),
            fallback_credit_token: Default::default(),
            resumption: Default::default(),
            server_timeout_minutes: Default::default(),
            context_management: Default::default(),
            compaction: Default::default(),
            thread: Default::default(),
        }
    }
}

/// The one-liner: `Prompt::from("…")` is [`Prompt::user`].
impl From<&str> for Prompt {
    fn from(text: &str) -> Self {
        Self::user(text)
    }
}

/// Capacity tier for a request. Set via [`Prompt::service_tier`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq, Eq))]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ServiceTier {
    /// Let the API choose the tier (priority when available).
    Auto,
    /// Use only the standard tier — never priority capacity.
    StandardOnly,
}

/// Inference speed: requested with [`Prompt::speed`] or, for a fallback
/// model, [`Fallback::speed`], and reported in
/// [`Usage::speed`](crate::response::Usage::speed).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Speed {
    /// The default speed.
    Standard,
    /// [Fast mode]: the same model with up to 2.5x the output tokens per
    /// second, at premium pricing and under its own rate limit.
    ///
    /// Only some models have it, and the others answer with a 400. On the
    /// Claude API, Fable 5.2, Mythos 5.2 and Opus 5.5 need no flag; Opus 5
    /// (research preview, by request) needs [`Beta::FastMode`].
    ///
    /// [Fast mode]: <https://platform.claude.com/docs/en/build-with-claude/fast-mode>
    /// [`Beta::FastMode`]: crate::Beta::FastMode
    Fast,
    /// A speed this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Where [inference runs]. Set via [`Prompt::inference_geo`]; when unset, the
/// workspace's own default applies. Models older than Claude 4.6 take none,
/// not even [`Global`](Self::Global), and answer with a 400.
///
/// [inference runs]: <https://platform.claude.com/docs/en/manage-claude/data-residency>
// No `Eu`: the API answers it with a 400, "inference_geo: must be one of
// ['global', 'us']" (captured 2026-12-23).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum InferenceGeo {
    /// Wherever there is capacity.
    Global,
    /// Only in the United States, at a higher price.
    Us,
    /// Any other region, by its wire name.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Who [pays for a request](https://platform.claude.com/docs/en/manage-claude/oauth-apps/linked-billing/link-and-bill-a-customer).
/// Set via [`Prompt::billing_policy`]; needs [`Beta::UserProfilesBilling`].
///
/// [`Beta::UserProfilesBilling`]: crate::Beta::UserProfilesBilling
#[derive(
    Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[serde(tag = "type", rename = "billing_policy")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(transform = crate::json_schema::Tag("billing_policy"))
)]
#[non_exhaustive]
pub struct BillingPolicy {
    /// Who is billed.
    #[serde(default)]
    pub bill_to: BillTo,
}

impl From<BillTo> for BillingPolicy {
    fn from(bill_to: BillTo) -> Self {
        Self { bill_to }
    }
}

/// Whom a [`BillingPolicy`] bills.
#[derive(
    Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum BillTo {
    /// Your own organization (`self` on the wire), as with no policy at all.
    #[default]
    #[serde(rename = "self")]
    Organization,
    /// The customer behind the client's [`user_profile_id`], which is then
    /// required. If they have not allowed your organization to bill them the
    /// request is refused, never billed to you. Not for batches: such a
    /// request in one is an error result.
    ///
    /// [`user_profile_id`]: crate::UserProfileId
    UserProfile,
    /// Anyone else, by the wire name.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Message turn order is incorrect. A pure prompt-construction fault the caller
/// can fix before any request is sent.
///
/// [`User`] and [`Assistant`] turns must alternate. A [`System`] turn may not
/// open the conversation; it must follow a user turn, or an assistant turn
/// [ending in a server-tool result](message::Message::ends_in_server_tool_result),
/// and either end the array or immediately precede an assistant turn. Several
/// in a row are held to that as one (probed on `count_tokens`, 2026-12-23).
///
/// **Directives:** a system message with no content that only sets the effort
/// ([`SystemMessage::effort`]) may stand anywhere, even first or between a
/// `tool_use` and its result, so the rules look through it.
///
/// **Server-tool exception:** two adjacent [`Assistant`] turns are permitted
/// when the first contains a [`ServerToolUse`] or [`McpToolUse`] block.
/// Anthropic pauses a
/// long-running server-tool turn with [`StopReason::PauseTurn`]; you continue
/// it by appending the paused turn back and resending, which yields adjacent
/// assistant turns that Anthropic merges server-side. Backends that emit
/// server-tool blocks accept this relaxed ordering, so the presence of such a
/// block is treated as evidence the backend allows it. This is a heuristic,
/// not a guarantee: a backend that emits `server_tool_use` yet enforces strict
/// alternation would be wrongly permitted here — but the failure surfaces as a
/// backend-side error, not silent corruption. Conversely, while a server tool
/// is still in flight *only* that continuation may follow
/// ([`UnfinishedServerToolUse`](Self::UnfinishedServerToolUse)).
///
/// **Compaction exception:** a [`Compaction`](message::Block::Compaction)
/// block stands in for the messages before it, so an assistant turn holding
/// one may open the conversation, and another assistant turn may follow a turn
/// that ends in one. A [`System`] turn may follow a turn that is nothing but
/// the block.
///
/// [`User`]: crate::prompt::message::Role::User
/// [`Assistant`]: crate::prompt::message::Role::Assistant
/// [`System`]: crate::prompt::message::Role::System
/// [`ServerToolUse`]: crate::prompt::message::Block::ServerToolUse
/// [`McpToolUse`]: crate::prompt::message::Block::McpToolUse
/// [`StopReason::PauseTurn`]: crate::response::StopReason::PauseTurn
// Deliberately NOT Serialize: serde's blanket `impl Serialize for Result`
// would otherwise let an un-unwrapped builder Result pass `impl Serialize`
// bounds (e.g. `client.message(prompt.messages(…))`) and reach the wire as
// `{"Ok": {…}}` — a silent 400. Without the derive that's a compile error.
// `#[non_exhaustive]`: the wire turn-order grammar keeps growing (the tool
// adjacency rules in #102 were the latest), so adding a variant must stay a
// non-breaking change. Downstream `match` needs a `_` arm.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum TurnOrderError {
    /// The first message must be from the user — assistant and system turns
    /// cannot open a conversation, except an assistant turn holding a
    /// [`Compaction`](message::Block::Compaction) block. Use the top-level
    /// [`Prompt::system`] field for from-the-start instructions.
    ///
    /// [`Prompt::system`]: Prompt::system
    #[error("the first message must be from the user, but it is a {} turn", .message.role)]
    BadFirst {
        /// The offending first message.
        message: Message,
    },
    /// `second` is not a legal turn after `first`. Either two user or two
    /// assistant turns are adjacent, or a [`System`] turn is misplaced — it
    /// must follow a user turn or an assistant turn
    /// [ending in a server-tool result](crate::prompt::message::Message::ends_in_server_tool_result)
    /// (or that is only a [`Compaction`](message::Block::Compaction) block),
    /// and must precede an assistant turn or end the array.
    ///
    /// [`System`]: crate::prompt::message::Role::System
    #[error("a {} turn may not immediately follow a {} turn", .second.role, .first.role)]
    BadTransition {
        /// The earlier message.
        first: Message,
        /// The message that may not follow it.
        second: Message,
    },
    /// A turn places a [`ToolResult`] after non-result content. The wire
    /// requires `tool_result` blocks to *lead* their (user) message — a
    /// contiguous leading run. `[text, tool_result]` is a 400; `[tool_result,
    /// text]` is accepted (verified live, 2026-06-12).
    ///
    /// [`ToolResult`]: crate::prompt::message::Block::ToolResult
    #[error("tool_result blocks must lead their message, but a {} turn places one after other content", .message.role)]
    ToolResultNotLeading {
        /// The offending message.
        message: Message,
    },
    /// A turn that isn't the user's holds a [`ToolResult`], which the API takes
    /// in user turns only. No model writes one, but another server's reply could
    /// have it: with that in the prompt, every later request would be refused.
    ///
    /// [`ToolResult`]: crate::prompt::message::Block::ToolResult
    #[error("only a user turn may have tool_result blocks, but a {} turn has one", .message.role)]
    MisplacedToolResult {
        /// The offending message.
        message: Message,
    },
    /// An [`Assistant`] turn emitted client [`ToolUse`] blocks the immediately
    /// following user turn does not answer: each client `tool_use` must have a
    /// matching leading [`ToolResult`] (by [`tool_use_id`]) in the next
    /// message.
    ///
    /// [`Assistant`]: crate::prompt::message::Role::Assistant
    /// [`ToolUse`]: crate::prompt::message::Block::ToolUse
    /// [`ToolResult`]: crate::prompt::message::Block::ToolResult
    /// [`tool_use_id`]: crate::tool::Result::tool_use_id
    #[error("{} client tool_use block(s) were not answered by the next turn: {}", .unanswered.len(), names(.unanswered))]
    UnansweredToolUse {
        /// The assistant message whose `tool_use` blocks went unanswered.
        message: Message,
        /// The `tool_use` ids with no matching leading `tool_result` next.
        unanswered: Vec<String>,
    },
    /// A non-assistant turn follows an [`Assistant`] turn with a server tool
    /// [still in flight](message::Message::unfinished_server_tool_uses)
    /// — a paused (`pause_turn`) turn. Only its continuation may follow:
    /// resend to resume it, or drop the whole paused turn. Abandoning it in
    /// place is a 400 on the wire.
    ///
    /// Or the turn also called client tools, and the server tool [waits] for
    /// their results: then a user turn of those, and nothing else, may
    /// follow, and the next assistant turn must have the server tool's
    /// result. [`Prompt::unfinished_server_tool_uses`] says when that is.
    ///
    /// [waits]: <https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons#when-a-server-tool-is-still-waiting>
    ///
    /// [`Assistant`]: crate::prompt::message::Role::Assistant
    #[error(
        "{} server or MCP tool call(s) are still in flight; only the results \
         of client tools called beside them, and then an assistant \
         continuation, may follow: {}",
        .unfinished.len(),
        names(.unfinished)
    )]
    UnfinishedServerToolUse {
        /// The assistant message with the in-flight server tool call(s).
        message: Message,
        /// The `server_tool_use` and `mcp_tool_use` ids no result answers
        /// yet.
        unfinished: Vec<String>,
    },
    /// A turn has two results for one [async call], the second perhaps
    /// [merged](Prompt::seat) in. An [`Assistant`] turn must come between
    /// them: hold the newer until after it, or [replace the older].
    ///
    /// [async call]: crate::tool::Result#async-calls
    /// [`Assistant`]: crate::prompt::message::Role::Assistant
    /// [replace the older]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/manage-async-tool-calls#after-a-response-that-you-leave-out>
    #[error(
        "two results for the call {} have no assistant turn between them",
        name(.tool_use_id)
    )]
    RepeatedToolResult {
        /// The message with the second result.
        message: Message,
        /// The call both answer.
        tool_use_id: String,
    },
    /// A result for an [async call] that has already ended: any result but a
    /// [running](crate::tool::Result::running) one ends its call, the first
    /// included. Drop the newer one.
    ///
    /// [async call]: crate::tool::Result#async-calls
    #[error(
        "a result for the call {} follows the one that ended it",
        name(.tool_use_id)
    )]
    ToolResultAfterEnd {
        /// The message with the late result.
        message: Message,
        /// The call that had ended.
        tool_use_id: String,
    },
    /// A [running](crate::tool::Result::running) result for a client
    /// toolset's call: only calls to custom tools can be async.
    #[error(
        "the call {} is to a toolset, which can't be answered as still \
         running",
        name(.tool_use_id)
    )]
    RunningToolsetCall {
        /// The message with the result.
        message: Message,
        /// The call it answers.
        tool_use_id: String,
    },
    /// A [`System`] turn that [offers or withdraws a tool][change] follows an
    /// assistant turn ending in a server-tool result, which the API takes for
    /// a paused one, directly or after other [`System`] turns. Resume the
    /// turn, then change the tools. [`Prompt::seat_with`] waits by itself.
    ///
    /// [`System`]: crate::prompt::message::Role::System
    /// [change]: SystemMessage::add_tool
    #[error(
        "a tool change may not directly follow a paused assistant turn; \
         resume it, then change the tools"
    )]
    ToolChangeAfterPause {
        /// The system message with the change.
        message: Message,
    },
    /// A turn holds a block of a `type` this crate doesn't know that was
    /// streamed in pieces it could not put together
    /// ([`UnknownBlock::is_unassembled`]). It is not what the model wrote, so
    /// it can be saved but not sent: take it out, or ask again without
    /// streaming.
    ///
    /// [`UnknownBlock::is_unassembled`]: crate::response::UnknownBlock::is_unassembled
    #[error(
        "a {} turn holds an unknown `{}` block that arrived in pieces this \
         crate could not assemble: remove it, or ask for the turn again \
         without streaming",
        .message.role,
        name(.kind)
    )]
    Unassembled {
        /// The message with the block.
        message: Message,
        /// The block's `type`.
        kind: String,
    },
    /// A turn holds JSON that is nested more than 100 deep, in the input of a
    /// call or a tool's result, say. `serde_json` reads no deeper than 127, so
    /// the prompt could be saved, but not loaded again. No tool needs it: a
    /// model that writes it is broken, or was told to.
    #[error(
        "a {} turn holds JSON nested {depth} deep: with more than {} the \
         prompt could be saved, but not loaded again",
        .message.role,
        crate::utils::MAX_DEPTH
    )]
    TooDeep {
        /// The message with it.
        message: Message,
        /// How deep the message's own JSON is nested.
        depth: usize,
    },
}
static_assertions::assert_impl_all!(TurnOrderError: Send, Sync);
// Not the messages, or events, in them.
debug_by_display!(TurnOrderError, PrewarmError, ApplyEventError);

/// Where in `history` a turn is whose client calls are answered, the last
/// thing in it, while server calls beside them [wait], and the ids of those.
/// [`None`] when no call waits.
///
/// [wait]: <https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons#when-a-server-tool-is-still-waiting>
fn waiting_calls(
    history: &[Message],
    resumable: bool,
) -> Option<(usize, Vec<&str>)> {
    let mut turns = history
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, turn)| !turn.is_directive());
    turns.next().filter(|(_, tail)| !tail.role.is_assistant())?;
    let (at, turn) = turns.find(|(_, turn)| turn.role.is_assistant())?;
    let waiting: Vec<_> = turn.in_flight(resumable).collect();
    (!waiting.is_empty()).then_some((at, waiting))
}

/// Check that `next` lets the [`waiting_calls`] of `history` run: until the
/// assistant turn that has their results, only a system turn or more
/// client results may come (probed on `count_tokens`, 2026-12-23).
fn check_waiting_calls(
    history: &[Message],
    next: &Message,
    resumable: bool,
) -> Result<(), TurnOrderError> {
    let Some((at, waiting)) = waiting_calls(history, resumable) else {
        return Ok(());
    };
    let runs = match next.role {
        message::Role::System => true,
        message::Role::User => next.has_only_tool_results(),
        message::Role::Assistant => waiting.iter().all(|id| {
            next.content
                .iter()
                .any(|block| block.server_tool_result_id() == Some(id))
                || message::answered_by_unknown(&next.content, id)
        }),
    };
    if runs {
        return Ok(());
    }
    Err(TurnOrderError::UnfinishedServerToolUse {
        // In range: `waiting_calls` found `at` in this `history`.
        message: history[at].clone(),
        unfinished: waiting.into_iter().map(String::from).collect(),
    })
}

/// Check every [async call](crate::tool::Result#async-calls) in `messages`:
/// its results have an assistant turn between them, and none follows the one
/// that ended it. Calls no [`running`](crate::tool::Result::running) result
/// answers are not checked, nor is a late result whose call or first result
/// isn't in `messages` (dropped before a compaction, say).
///
/// Consecutive user turns count as one, as they do for the API.
fn check_async_results<'m>(
    messages: impl IntoIterator<Item = &'m Message>,
) -> Result<(), TurnOrderError> {
    /// What a call's results so far say.
    struct Call {
        /// Whether one of them was `running`.
        is_async: bool,
        ended: bool,
        /// How many assistant turns came before the newest.
        round: usize,
    }

    let mut calls: BTreeMap<&str, Call> = BTreeMap::new();
    let mut round = 0;
    for message in messages {
        if message.role == message::Role::Assistant {
            round += 1;
            // A backend may reuse an id: a new call, as the API reads it too.
            message.client_tool_use_ids().for_each(|id| {
                calls.remove(id);
            });
        }
        for result in message.tool_results() {
            let running = result.is_running();
            let id: &str = &result.tool_use_id;
            let earlier = calls.insert(
                id,
                Call {
                    is_async: running,
                    ended: !running,
                    round,
                },
            );
            let Some(earlier) = earlier else { continue };
            if !(earlier.is_async || running) {
                continue;
            }
            if earlier.round == round {
                return Err(TurnOrderError::RepeatedToolResult {
                    message: message.clone(),
                    tool_use_id: id.into(),
                });
            }
            if earlier.ended {
                return Err(TurnOrderError::ToolResultAfterEnd {
                    message: message.clone(),
                    tool_use_id: id.into(),
                });
            }
            calls.entry(id).and_modify(|call| call.is_async = true);
        }
    }
    Ok(())
}

/// Error from [`Prompt::add_examples`]: an exemplar failed to serialize, or
/// inserting the example pairs violated [turn order].
///
/// Kept separate from the runtime [`Error`](crate::client::Error) (reqwest, Anthropic, …)
/// because both arms are pure prompt-construction faults the caller can fix
/// before any request is sent.
///
/// [turn order]: TurnOrderError
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExamplesError {
    /// An exemplar could not be serialized to JSON.
    #[error("failed to serialize example to JSON: {0}")]
    Serialize(#[from] serde_json::Error),
    /// Appending the example pairs collided with a preceding turn.
    #[error(transparent)]
    TurnOrder(#[from] TurnOrderError),
}
static_assertions::assert_impl_all!(ExamplesError: Send, Sync);

/// Why [`Prompt::prewarm`] made no request: it would have been billed and
/// warmed nothing, been refused, or cost the caller something.
// Not `Serialize`, like `TurnOrderError`.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum PrewarmError {
    /// No cache breakpoint is set, or only an [automatic](Prompt::auto_cache)
    /// one with no block to go on. Set one, as [`Prompt::cache`] does.
    #[error("nothing would be cached: the prompt has no cache breakpoint")]
    NothingToCache,
    /// The prompt [continues a thread](Prompt::on_thread). A response can be
    /// continued once, and the pre-warm would be that once. The API holds the
    /// conversation anyway: warm the whole prompt instead.
    #[error("a request that continues a thread can't be pre-warmed")]
    ThreadContinue,
    /// The last turn isn't over: a call of your tools has no result, or the API
    /// has yet to run one of its own (a server tool's or an MCP server's),
    /// which it would, zero output tokens or not. Warm the prompt once that is
    /// settled.
    #[error("the last turn isn't over: no result yet for {}", names(.calls))]
    Unfinished {
        /// The ids of the calls.
        calls: Vec<String>,
    },
}
static_assertions::assert_impl_all!(PrewarmError: Send, Sync);

/// What [`Prompt::seat`] did with a message — the seating outcome a driver
/// branches on instead of diffing [`messages`](Prompt::messages) lengths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Seated {
    /// Placed as a fresh turn (the tail was a different role, or the message
    /// was a [`System`](message::Role::System) note the tail could legally
    /// follow, so it seated immediately).
    Appended,
    /// Concatenated onto the same-role tail — what Anthropic does server-side,
    /// and what keeps the conversation legal for strict-alternation backends.
    Merged,
    /// A [`System`](message::Role::System) note held in the caller's buffer
    /// because the tail forbids a system turn; it seats on the first later
    /// [`seat_with`](Prompt::seat_with) that opens a legal slot.
    Buffered,
}

impl Seated {
    /// Whether new content reached [`messages`](Prompt::messages) — true for
    /// [`Appended`](Seated::Appended) and [`Merged`](Seated::Merged), false for
    /// [`Buffered`](Seated::Buffered). Lets a driver skip a model call on a
    /// beat that only buffered.
    pub fn advanced(self) -> bool {
        !matches!(self, Seated::Buffered)
    }
}

impl Prompt {
    /// A [`Prompt::default`] opening with one [`User`] turn — the line every
    /// program starts with. No [`TurnOrderError`] to handle: a lone turn of
    /// text, image or document content is always legal. [`ToolResult`]
    /// blocks are the exception (an opening turn has no `tool_use` for them
    /// to answer, and they must lead) — [`add_message`] is the checked path;
    /// here a debug build asserts [`check_turn_order`].
    ///
    /// ```
    /// use misanthropic::Prompt;
    ///
    /// let prompt = Prompt::user("What is 2+2?").system("Be terse.");
    /// assert_eq!(prompt.messages.len(), 1);
    /// ```
    ///
    /// [`User`]: message::Role::User
    /// [`ToolResult`]: message::Block::ToolResult
    /// [`add_message`]: Prompt::add_message
    /// [`check_turn_order`]: Prompt::check_turn_order
    pub fn user(content: impl Into<Content>) -> Self {
        let prompt = Self {
            messages: vec![Message::new(message::Role::User, content)],
            ..Self::default()
        };
        debug_assert!(
            prompt.check_turn_order().is_ok(),
            "Prompt::user: tool_result blocks must lead the turn"
        );
        prompt
    }

    /// Turn streaming on.
    ///
    /// **Note**: [`Client::stream`] and [`Client::message`] are more ergonomic
    /// and will overwrite this setting.
    ///
    /// [`Client::stream`]: crate::Client::stream
    /// [`Client::message`]: crate::Client::message
    pub fn stream(mut self) -> Self {
        self.stream = Some(true);
        self
    }

    /// Turn streaming off.
    ///
    /// **Note**: [`Client::stream`] and [`Client::message`] are more ergonomic
    /// and will overwrite this setting.
    ///
    /// [`Client::stream`]: crate::Client::stream
    /// [`Client::message`]: crate::Client::message
    pub fn no_stream(mut self) -> Self {
        self.stream = Some(false);
        self
    }

    /// Set the [`model`] to a [`Model`].
    ///
    /// [`model`]: Prompt::model
    pub fn model<M>(mut self, model: M) -> Self
    where
        M: Into<model::Model>,
    {
        self.model = model.into();
        self
    }

    /// Pick the first of `preferred` [`Role`]s the current [`model`] supports,
    /// for seating a pushed [`Notification`](crate::tool::Notification). Only
    /// [`Role::System`] is capability-gated (see [`supports_system_role`]);
    /// [`User`] and [`Assistant`] are always available. An empty list (or one
    /// whose every entry is unsupported) falls back to [`User`].
    ///
    /// [`supports_system_role`]: crate::model::Model::supports_system_role
    ///
    /// [`model`]: Prompt::model
    /// [`Role`]: message::Role
    /// [`Role::System`]: message::Role::System
    /// [`User`]: message::Role::User
    /// [`Assistant`]: message::Role::Assistant
    pub fn resolve_role(&self, preferred: &[message::Role]) -> message::Role {
        self.model.resolve_role(preferred)
    }

    /// Replace the [`messages`] from an iterable of [`Message`]s. To append,
    /// use [`add_messages`] or [`push_messages`].
    ///
    /// # Errors
    /// - If the turn order is incorrect.
    ///
    /// [`messages`]: Prompt::messages
    /// [`add_messages`]: Prompt::add_messages
    /// [`push_messages`]: Prompt::push_messages
    pub fn messages<M, Ms>(
        mut self,
        messages: Ms,
    ) -> Result<Self, TurnOrderError>
    where
        M: Into<Message>,
        Ms: IntoIterator<Item = M>,
    {
        self.messages = messages.into_iter().map(Into::into).collect();
        self.check_turn_order()?;
        Ok(self)
    }

    /// Check the turn order of [`messages`]. Returns the **first** placement
    /// violation found.
    ///
    /// The later results of an [async call] are checked like any other, but
    /// not that [`tools`](Prompt::tools) declares [`Wait`](crate::tool::Wait).
    ///
    /// [async call]: crate::tool::Result#async-calls
    /// [`messages`]: Prompt::messages
    pub fn check_turn_order(&self) -> Result<(), TurnOrderError> {
        self.check_turn_order_from(0)
    }

    /// [`Self::check_turn_order`], where the messages before the one `at` this
    /// index were each checked, though not against those from there on.
    fn check_turn_order_from(&self, at: usize) -> Result<(), TurnOrderError> {
        let turns = self.messages.iter().filter(|m| !m.is_directive());
        if let Some(first) = turns.clone().next().filter(|m| !m.may_open()) {
            return Err(TurnOrderError::BadFirst {
                message: first.clone(),
            });
        }
        for message in self.messages.iter().skip(at) {
            message.check_assembled()?;
            message.check_depth()?;
            Self::check_results(message)?;
        }
        turns.clone().zip(turns.clone().skip(1)).try_for_each(
            |(turn, next)| turn.may_precede_if(next, self.is_resumable()),
        )?;
        self.messages
            .iter()
            .enumerate()
            .try_for_each(|(at, next)| {
                // In range: `at` is the index of `next`.
                check_waiting_calls(
                    &self.messages[..at],
                    next,
                    self.is_resumable(),
                )
            })?;
        check_async_results(&self.messages)?;
        // The API judges consecutive system turns together.
        let mut paused = false;
        for turn in turns {
            if !turn.role.is_system() {
                paused = turn.ends_in_server_tool_result();
            } else if paused && turn.changes_tools() {
                return Err(TurnOrderError::ToolChangeAfterPause {
                    message: turn.clone(),
                });
            }
        }
        Ok(())
    }

    /// Whether the last turn that isn't a system one ends in a server-tool
    /// result, so that the API takes no tool change next.
    fn holds_tool_changes(&self) -> bool {
        self.messages
            .iter()
            .rev()
            .find(|m| !m.role.is_system())
            .is_some_and(|m| m.ends_in_server_tool_result())
    }

    /// The token of the paused turn the next request continues.
    #[cfg(feature = "chat")]
    pub(crate) fn resumption_token(&self) -> Option<&ResumptionToken> {
        self.resumption.as_ref()?.token()
    }

    /// Whether [`resumption`](Self::resumption) is enabled, so that a turn
    /// goes back whole and the API skips what a declining model left in it.
    pub(crate) fn is_resumable(&self) -> bool {
        matches!(self.resumption, Some(Resumption::Enabled { .. }))
    }

    /// The last message that isn't a [directive] (a message which only sets
    /// the effort): the turn whatever comes next follows.
    ///
    /// [directive]: message::RoleMessage::is_directive
    pub(crate) fn last_turn(&self) -> Option<&Message> {
        self.messages.iter().rev().find(|m| !m.is_directive())
    }

    /// A turn's [`ToolResult`](message::Block::ToolResult) blocks must lead
    /// (the within-message half of #102; the pairwise half lives in
    /// [`Message::may_precede`]), in a user turn, and no toolset's call can be
    /// running.
    fn check_results(message: &Message) -> Result<(), TurnOrderError> {
        if !message.role.is_user() && message.tool_results().next().is_some() {
            return Err(TurnOrderError::MisplacedToolResult {
                message: message.clone(),
            });
        }
        if !message.results_lead() {
            return Err(TurnOrderError::ToolResultNotLeading {
                message: message.clone(),
            });
        }
        let running =
            |r: &&tool::Result| r.toolset_name.is_some() && r.is_running();
        match message.tool_results().find(running) {
            None => Ok(()),
            Some(result) => Err(TurnOrderError::RunningToolsetCall {
                message: message.clone(),
                tool_use_id: result.tool_use_id.to_string(),
            }),
        }
    }

    /// Add a [`Message`] to [`messages`]. For several, use [`add_messages`].
    ///
    /// # Errors
    /// - If the turn order is incorrect. The prompt is gone then: to keep it,
    ///   use [`push_message`].
    ///
    /// [`messages`]: Prompt::messages
    /// [`add_messages`]: Prompt::add_messages
    /// [`push_message`]: Prompt::push_message
    pub fn add_message<M>(mut self, message: M) -> Result<Self, TurnOrderError>
    where
        M: Into<Message>,
    {
        let message: Message = message.into();
        self.push_message(message)?;
        Ok(self)
    }

    /// Push a [`Message`] to [`messages`]. Like [`add_message`] but in place.
    /// To add several, all or none, use [`push_messages`].
    ///
    /// # Errors
    /// - If the turn order is incorrect (and leaves self unmodified).
    ///
    /// [`add_message`]: Prompt::add_message
    /// [`messages`]: Prompt::messages
    /// [`push_messages`]: Prompt::push_messages
    pub fn push_message<M>(
        &mut self,
        message: M,
    ) -> Result<&mut Self, TurnOrderError>
    where
        M: Into<Message>,
    {
        let message: Message = message.into();
        message.check_assembled()?;
        message.check_depth()?;
        Self::check_results(&message)?;
        match self.last_turn() {
            Some(last) => {
                last.may_precede_if(&message, self.is_resumable())?;
                self.check_waiting_calls(&message)?;
                self.check_late_results(&message)?;
                if message.changes_tools() && self.holds_tool_changes() {
                    return Err(TurnOrderError::ToolChangeAfterPause {
                        message,
                    });
                }
            }
            None if message.is_directive() => {}
            None => {
                // The first message must be a user message (or a summary).
                if !message.may_open() {
                    return Err(TurnOrderError::BadFirst {
                        message: message.clone(),
                    });
                }
            }
        }
        self.messages.push(message);
        Ok(self)
    }

    /// [`check_waiting_calls`] as if `message` followed, or merged into, the
    /// tail.
    fn check_waiting_calls(
        &self,
        message: &Message,
    ) -> Result<(), TurnOrderError> {
        check_waiting_calls(&self.messages, message, self.is_resumable())
    }

    /// Ids of the server tool calls the API has yet to run before the
    /// conversation can go on: those a paused turn at the end [left in
    /// flight], or those that [wait] under the results of the client tools
    /// called beside them. While there are any, send the prompt as it is; a
    /// user turn of anything but tool results is an
    /// [`UnfinishedServerToolUse`](TurnOrderError::UnfinishedServerToolUse).
    ///
    /// [left in flight]: message::RoleMessage::unfinished_server_tool_uses
    /// [wait]: <https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons#when-a-server-tool-is-still-waiting>
    pub fn unfinished_server_tool_uses(&self) -> Vec<&str> {
        match self.last_turn() {
            Some(tail) if tail.role.is_assistant() => {
                tail.in_flight(self.is_resumable()).collect()
            }
            _ => waiting_calls(&self.messages, self.is_resumable())
                .map(|(_, waiting)| waiting)
                .unwrap_or_default(),
        }
    }

    /// Where the assistant turn is whose server calls wait: see
    /// [`waiting_calls`].
    #[cfg(feature = "chat")]
    pub(crate) fn waiting_turn(&self) -> Option<usize> {
        waiting_calls(&self.messages, self.is_resumable()).map(|(at, _)| at)
    }

    /// [`check_async_results`] as if `message` followed, or merged into, the
    /// tail. Only a result the tail didn't call for, or a second one for the
    /// same call, can break its rules, so nothing else pays for the scan.
    fn check_late_results(
        &self,
        message: &Message,
    ) -> Result<(), TurnOrderError> {
        let mut called: std::collections::BTreeSet<&str> = self
            .last_turn()
            .into_iter()
            .flat_map(Message::client_tool_use_ids)
            .collect();
        if message
            .tool_results()
            .all(|r| called.remove(&*r.tool_use_id))
        {
            return Ok(());
        }
        check_async_results(self.messages.iter().chain([message]))
    }

    /// Extend the [`messages`] from an iterable. For an in-place version, see
    /// [`push_messages`].
    ///
    /// # Errors
    /// - If the turn order is incorrect.
    ///
    /// [`messages`]: Prompt::messages
    /// [`push_messages`]: Prompt::push_messages
    pub fn add_messages<M, Ms>(
        mut self,
        messages: Ms,
    ) -> Result<Self, TurnOrderError>
    where
        M: Into<Message>,
        Ms: IntoIterator<Item = M>,
    {
        self.push_messages(messages)?;
        Ok(self)
    }

    /// Push many [`Message`]s to [`messages`]. Like [`add_messages`] but in
    /// place.
    ///
    /// # Errors
    /// - If the turn order is incorrect (and leaves self unmodified).
    ///
    /// [`add_messages`]: Prompt::add_messages
    /// [`messages`]: Prompt::messages
    pub fn push_messages<M, Ms>(
        &mut self,
        messages: Ms,
    ) -> Result<&mut Self, TurnOrderError>
    where
        M: Into<Message>,
        Ms: IntoIterator<Item = M>,
    {
        let before = self.messages.len();
        self.messages.extend(messages.into_iter().map(Into::into));
        if let Err(e) = self.check_turn_order_from(before) {
            // Undo our changes.
            self.messages.truncate(before);

            Err(e)
        } else {
            Ok(self)
        }
    }

    /// Append `message`, keeping the conversation legal *and* portable, as
    /// [`seat_with`](Self::seat_with) does, for a caller with no [`System`]
    /// notes to hold back. One that can't go here is an error, and the caller
    /// still has to place it.
    ///
    /// ```
    /// # use misanthropic::{Prompt, prompt::{Seated, message::Role}};
    /// # fn main() -> Result<(), misanthropic::prompt::TurnOrderError> {
    /// let mut prompt = Prompt::user("Hi.");
    /// assert_eq!(prompt.seat((Role::User, "Hello?"))?, Seated::Merged);
    /// assert_eq!(prompt.seat((Role::Assistant, "Hi!"))?, Seated::Appended);
    /// // It has to wait for the next user turn.
    /// assert!(prompt.seat((Role::System, "Be terse.")).is_err());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// [`TurnOrderError`] if the append (or merge) would break turn order. The
    /// prompt is then as it was.
    ///
    /// [`System`]: message::Role::System
    pub fn seat<M>(&mut self, message: M) -> Result<Seated, TurnOrderError>
    where
        M: Into<Message>,
    {
        let mut waiting = vec![];
        let seated = self.seat_with(message, &mut waiting)?;
        // At most the one note. The gate says why it can't go here, or takes
        // it: one that only sets the effort may go anywhere.
        match waiting.pop() {
            Some(note) => self.push_message(note).map(|_| Seated::Appended),
            None => Ok(seated),
        }
    }

    /// Append `message`, keeping the conversation legal *and* portable — the
    /// wire-seating kernel shared by every driver ([`Chat`], the agentkit
    /// reactor). Three behaviours in one entry point, reported by [`Seated`]:
    ///
    /// - **same-role tail → merge.** Consecutive same-role turns concatenate
    ///   (what Anthropic does server-side; required by strict-alternation
    ///   backends). The merge re-checks the within-message
    ///   [`ToolResult`](message::Block::ToolResult)-must-lead rule and errors
    ///   [`ToolResultNotLeading`] rather than trailing a result behind other
    ///   content.
    /// - **[`System`](message::Role::System) content → seat when legal, else
    ///   buffer.** Operator content never rides the user channel. It seats the
    ///   moment the tail permits a system turn — after a user turn, or an
    ///   assistant turn [ending in a server-tool result][ends] (checked with
    ///   [`may_precede`], the wire rule, stricter than the docs) — concatenating
    ///   into the tail if that tail is *itself* a system turn. Otherwise it
    ///   accumulates in `pending` to seat on the first later `seat_with` that
    ///   opens a slot. Buffering never errors. Notes that last differently
    ///   ([`clear_at`]) or set the [`effort`] stay messages of their own, in
    ///   order. (An effort-only message may stand anywhere, but waits here
    ///   too: it applies from the next user turn either way.)
    /// - **anything else → append** through the full turn-order gate
    ///   ([`push_message`]).
    ///
    /// After a system turn is seated the tail is [`System`], so the **caller**
    /// must pass the turn to the assistant next; seating another user turn
    /// there is an illegal [`BadTransition`]. `pending` is caller-owned (a
    /// driver's per-session field) so casual code that never touches system
    /// notes keeps [`add_message`]/[`push_message`], or [`seat`](Self::seat).
    ///
    /// A turn that fell back midway is seated without what the declining model
    /// left that the API won't take back (see
    /// [`Content::drop_declined`]), unless the prompt is
    /// [`resumable`](Self::resumable).
    ///
    /// Which response turns to seat is the response's
    /// [`Disposition`](crate::response::Disposition) — never a clipped one.
    ///
    /// # Errors
    /// [`TurnOrderError`] if the append (or merge) would break turn order.
    /// System content is buffered, not appended, so it never errors here (but
    /// for an [`Unassembled`](TurnOrderError::Unassembled) block, or one that
    /// is [`TooDeep`](TurnOrderError::TooDeep)).
    ///
    /// [`Chat`]: <https://docs.rs/misanthropic/latest/misanthropic/chat/struct.Chat.html>
    /// [`clear_at`]: SystemMessage::clear_at
    /// [`effort`]: SystemMessage::effort
    /// [`may_precede`]: message::Message::may_precede
    /// [ends]: message::Message::ends_in_server_tool_result
    /// [`System`]: message::Role::System
    /// [`ToolResultNotLeading`]: TurnOrderError::ToolResultNotLeading
    /// [`BadTransition`]: TurnOrderError::BadTransition
    /// [`push_message`]: Prompt::push_message
    /// [`add_message`]: Prompt::add_message
    pub fn seat_with<M>(
        &mut self,
        message: M,
        pending: &mut Vec<SystemMessage>,
    ) -> Result<Seated, TurnOrderError>
    where
        M: Into<Message>,
    {
        let message: Message = message.into();
        message.check_assembled()?;
        message.check_depth()?;
        Self::check_results(&message)?;

        // Operator content never seats onto the user channel: buffer it, and
        // seat it the instant the tail allows.
        if message.role.is_system() {
            // Can't panic: that is only refused for another role.
            let note = message
                .try_into()
                .expect("a System message converts to SystemMessage");
            Self::buffer(pending, note);
            return Ok(self
                .try_seat_pending(pending)
                .unwrap_or(Seated::Buffered));
        }

        // A same-role tail merges; any other placement is a fresh turn through
        // the full legality gate.
        let merges =
            self.messages.last().is_some_and(|m| m.role == message.role);
        if merges {
            self.check_waiting_calls(&message)?;
            self.check_late_results(&message)?;
        }
        let outcome = match self.messages.last_mut() {
            Some(last) if merges => {
                Self::merge_into(last, message)?;
                Seated::Merged
            }
            _ => {
                self.push_message(message)?;
                Seated::Appended
            }
        };

        // A resumable turn goes back whole; otherwise what a declining model
        // left behind has to go, from the whole turn: it may have declined
        // while continuing one that was seated paused.
        if !self.is_resumable()
            && let Some(tail) = self.messages.last_mut()
            && tail.role.is_assistant()
        {
            let _dropped = tail.content.drop_declined();
            #[cfg(feature = "log")]
            if !_dropped.is_empty() {
                log::debug!(
                    "Dropped {} block(s) of a model that declined.",
                    _dropped.len()
                );
            }
        }

        // The tail just advanced — a buffered note may now have a legal slot.
        let _ = self.try_seat_pending(pending);
        Ok(outcome)
    }

    /// Concatenate `message` onto same-role `tail`, upholding the
    /// within-message "[`ToolResult`](message::Block::ToolResult) blocks must
    /// lead" rule (#102). Appending to the tail never disturbs its *leading*
    /// result run, so the predecessor adjacency [`push_message`] already
    /// checked is preserved — results-lead over the concatenation is all we
    /// re-check here (`check_late_results` has had the async calls).
    ///
    /// [`push_message`]: Prompt::push_message
    fn merge_into(
        tail: &mut Message,
        message: Message,
    ) -> Result<(), TurnOrderError> {
        // Would a result block fall behind non-result content once joined?
        let mut seen_non_result = false;
        let leads =
            tail.content
                .iter()
                .chain(message.content.iter())
                .all(|block| {
                    if block.is_tool_result() {
                        !seen_non_result
                    } else {
                        seen_non_result = true;
                        true
                    }
                });
        if !leads {
            return Err(TurnOrderError::ToolResultNotLeading { message });
        }
        tail.content.extend(message.content);
        Ok(())
    }

    /// Add `note` to the end of `pending`, joining the last one when they
    /// last as long and neither sets the effort.
    pub(crate) fn buffer(
        pending: &mut Vec<SystemMessage>,
        note: SystemMessage,
    ) {
        match pending.last_mut() {
            Some(last) if last.absorbs(&note) => last.extend(note.content),
            _ => pending.push(note),
        }
    }

    /// Place the `pending` notes when the tail allows, reporting *how* the
    /// last one went (or `None` if they stay buffered): concatenated into a
    /// [`System`](message::Role::System) tail that lasts as long
    /// ([`Merged`](Seated::Merged)), else as a turn of its own
    /// ([`Appended`](Seated::Appended)).
    ///
    /// The invariant this maintains — a *separately-buffered* note lingers only
    /// while the tail forbids a system turn — is why no pre-request flush is
    /// needed: there is never a legal-but-unseated note at a request boundary.
    fn try_seat_pending(
        &mut self,
        pending: &mut Vec<SystemMessage>,
    ) -> Option<Seated> {
        if pending.is_empty() || !self.takes_a_note() {
            return None;
        }
        // All wait for one that must, to stay in order.
        let changes = |note: &SystemMessage| {
            note.content.iter().any(message::Block::is_tool_change)
        };
        if pending.iter().any(changes) && self.holds_tool_changes() {
            return None;
        }
        let mut seated = None;
        for note in pending.drain(..) {
            seated = Some(match self.messages.last_mut() {
                Some(last) if last.absorbs(&note) => {
                    last.extend(note.content);
                    Seated::Merged
                }
                _ => {
                    self.messages.push(note.into());
                    Seated::Appended
                }
            });
        }
        seated
    }

    /// Whether a system turn with content may come next, by the turn-order
    /// rules ([`may_precede`](message::Message::may_precede)).
    fn takes_a_note(&self) -> bool {
        let note = Message::new(message::Role::System, "note");
        self.last_turn().is_some_and(|tail| {
            tail.may_precede_if(&note, self.is_resumable()).is_ok()
        })
    }

    /// Let other models answer, server-side, when [`model`] refuses:
    /// [`Fallbacks::Default`], or a list of [`Model`]s or [`Fallback`]s.
    /// Needs [`Beta::ServerSideFallback`].
    ///
    /// ```no_run
    /// # #[cfg(feature = "client")]
    /// # async fn ask(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// use misanthropic::{Beta, Id, Prompt, prompt::Fallbacks};
    ///
    /// let prompt = Prompt::user("How do I prevent buffer overflows in C?")
    ///     .model(Id::Opus56)
    ///     .fallbacks(Fallbacks::Default);
    ///
    /// let client = client.beta(Beta::ServerSideFallback);
    /// let reply = client.message(&prompt).await?;
    /// if reply.used_fallback() {
    ///     println!("answered by {}", reply.model.name());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Keep it (and the flag) on the conversation's later requests: for
    /// about an hour they go [straight to the model that answered].
    ///
    /// [`model`]: Prompt::model
    /// [`Model`]: model::Model
    /// [`Beta::ServerSideFallback`]: crate::Beta::ServerSideFallback
    /// [straight to the model that answered]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/server-side-fallback/responses#sticky-routing>
    pub fn fallbacks(mut self, fallbacks: impl Into<Fallbacks>) -> Self {
        self.fallbacks = Some(fallbacks.into());
        self
    }

    /// Retry a refused request on another model without paying to cache the
    /// conversation again: send the refusal's token, within 5 minutes, with
    /// the same prompt and betas but for the [`model`] (and no
    /// [`fallbacks`]). Needs [`Beta::FallbackCredit`] on both requests, or
    /// [`Beta::ServerSideFallback`] on the first. See [fallback credit].
    ///
    /// ```no_run
    /// # #[cfg(feature = "client")]
    /// # async fn ask(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// use misanthropic::{Beta, Id, Prompt, prompt::FallbackCredit};
    ///
    /// let client = client.beta(Beta::FallbackCredit);
    /// let prompt = Prompt::user("How do I prevent buffer overflows in C?")
    ///     .model(Id::Opus56);
    ///
    /// let mut reply = client.message(&prompt).await?;
    /// let details = reply.stop_details.take();
    /// if let Some(token) = details.and_then(|d| d.fallback_credit_token) {
    ///     // Served at the normal price if the credit doesn't apply.
    ///     let credit = FallbackCredit::from(token).best_effort();
    ///     let retry = prompt.model(Id::Opus5).fallback_credit_token(credit);
    ///     reply = client.message(&retry).await?;
    ///     println!("{:?}", reply.usage.fallback_credit);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Clear it once the retry is answered. If server tools ran before the
    /// refusal, the retry has to [continue the refused response] instead.
    /// Not redeemed in a batch or by a request that continues a
    /// [thread](Self::on_thread), refused on a [`resumable`](Self::resumable)
    /// one, and left out by [`Client::count_tokens`].
    ///
    /// [`model`]: Self::model
    /// [`fallbacks`]: Self::fallbacks
    /// [`Beta::FallbackCredit`]: crate::Beta::FallbackCredit
    /// [`Beta::ServerSideFallback`]: crate::Beta::ServerSideFallback
    /// [fallback credit]: <https://platform.claude.com/docs/en/build-with-claude/fallback-credit>
    /// [continue the refused response]: <https://platform.claude.com/docs/en/build-with-claude/fallback-credit/redemption#retry-forms>
    /// [`Client::count_tokens`]: crate::Client::count_tokens
    pub fn fallback_credit_token(
        mut self,
        credit: impl Into<FallbackCredit>,
    ) -> Self {
        self.fallback_credit_token = Some(credit.into());
        self
    }

    /// Let a turn that stops at a limit ([`MaxTokens`], [`ServerTimeout`] or
    /// [`PauseTurn`]) continue in a later request, from where it stopped:
    /// [Resumable Messages]. Needs [`Beta::Resumption`]. Continue it with
    /// [`Self::resume`].
    ///
    /// With this on, an incomplete block is in
    /// [`Message::incomplete_content`], never in the content.
    ///
    /// [`MaxTokens`]: crate::response::StopReason::MaxTokens
    /// [`ServerTimeout`]: crate::response::StopReason::ServerTimeout
    /// [`PauseTurn`]: crate::response::StopReason::PauseTurn
    /// [Resumable Messages]: <https://platform.claude.com/docs/en/build-with-claude/resumption>
    /// [`Beta::Resumption`]: crate::Beta::Resumption
    /// [`Message::incomplete_content`]: crate::response::Message::incomplete_content
    pub fn resumable(self) -> Self {
        self.resumption(Resumption::enabled())
    }

    /// Set the [`Resumption`], or the [`ResumptionToken`] to continue with.
    /// Most callers want [`Self::resumable`] and [`Self::resume`].
    pub fn resumption(mut self, resumption: impl Into<Resumption>) -> Self {
        self.resumption = Some(resumption.into());
        self
    }

    /// Make this the request that continues `response`, if it paused with a
    /// [token]: seat its complete blocks, and take its token and
    /// [`container`]. Returns whether it did. If not, the turn is over (or
    /// has [no token]): only a spent token is removed, and `response` is
    /// yours to [`seat`](Self::seat) or drop.
    ///
    /// Every request is billed, so bound the loop:
    ///
    /// ```no_run
    /// # #[cfg(feature = "client")]
    /// # async fn write(
    /// #     client: misanthropic::Client,
    /// # ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// use misanthropic::{Beta, Id, Prompt};
    ///
    /// let client = client.beta(Beta::Resumption);
    /// let mut prompt = Prompt::user("Write a long guide to SQL indexes.")
    ///     .model(Id::Opus56)
    ///     .resumable();
    ///
    /// let mut reply = client.message(&prompt).await?;
    /// for _ in 0..3 {
    ///     if !prompt.resume(&reply)? {
    ///         break;
    ///     }
    ///     reply = client.message(&prompt).await?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Change nothing else in between but the [few fields that can change].
    /// A streamed response goes through [`FilterExt::with_message`] first: a
    /// resumed one can't be [applied to the prompt] event by event.
    ///
    /// Client calls in the paused turn wait: answer all of the turn's once
    /// it stops at [`ToolUse`].
    ///
    /// # Errors
    /// [`TurnOrderError`] if the response can't follow the last message.
    ///
    /// [token]: crate::response::Message::resumption_token
    /// [`FilterExt::with_message`]: crate::stream::FilterExt::with_message
    /// [applied to the prompt]: Self::handle_stream_event
    /// [`container`]: crate::response::Message::container
    /// [no token]: <https://platform.claude.com/docs/en/build-with-claude/resumption-troubleshooting#the-response-has-no-token>
    /// [few fields that can change]: <https://platform.claude.com/docs/en/build-with-claude/resumption-requests#fields-that-can-change>
    /// [`ToolUse`]: crate::response::StopReason::ToolUse
    pub fn resume(
        &mut self,
        response: &crate::response::Message,
    ) -> Result<bool, TurnOrderError> {
        let Some(token) = response.resumption_token() else {
            self.forget_resumption_token();
            return Ok(false);
        };

        if !response.inner.content.is_empty() {
            let blocks: Message = response.inner.clone().into();
            blocks.check_depth()?;
            Self::check_results(&blocks)?;
            match self.messages.last_mut() {
                Some(last) if last.role.is_assistant() => {
                    Self::merge_into(last, blocks)?;
                }
                _ => {
                    self.push_message(blocks)?;
                }
            }
        }
        let container = response.container.as_ref();
        self.continue_with(token.clone(), container.map(|c| c.id.clone()));
        Ok(true)
    }

    /// Send this `token` next, for the turn it paused, and the id of the
    /// `container` it ran in. The skills asked for stay: no other field may
    /// change on a resuming request.
    pub(crate) fn continue_with(
        &mut self,
        token: ResumptionToken,
        container: Option<std::borrow::Cow<'static, str>>,
    ) {
        self.reuse_container(container);
        self.resumption = Some(token.into());
    }

    /// Run the next request in the container with this id, if any, keeping
    /// the skills asked for.
    pub(crate) fn reuse_container(
        &mut self,
        id: Option<std::borrow::Cow<'static, str>>,
    ) {
        if id.is_some() {
            self.container.get_or_insert_default().id = id;
        }
    }

    /// Run the next request in a new container, keeping the skills asked for.
    #[cfg(feature = "chat")]
    pub(crate) fn leave_container(&mut self) {
        self.container = self
            .container
            .take()
            .filter(|container| !container.skills.is_empty())
            .map(|container| Container {
                id: None,
                ..container
            });
    }

    /// Remove a spent [`ResumptionToken`], leaving the prompt
    /// [`resumable`](Self::resumable) if it is.
    pub(crate) fn forget_resumption_token(&mut self) {
        if let Some(Resumption::Enabled { token }) = &mut self.resumption {
            *token = None;
        }
    }

    /// Set [`Self::server_timeout_minutes`], from 15 to 60.
    pub fn server_timeout_minutes(mut self, minutes: u8) -> Self {
        self.server_timeout_minutes = Some(minutes);
        self
    }

    /// Set the [`max_tokens`]. If this is reached, the [`StopReason`] will be
    /// [`MaxTokens`] in the [`response::Message::stop_reason`].
    ///
    /// Zero asks for no answer: a cache pre-warm, whose reply is an empty
    /// message ([`is_prewarm`]). Use [`prewarm`](Self::prewarm) for one, as it
    /// sees to the breakpoints.
    ///
    /// [`is_prewarm`]: crate::response::Message::is_prewarm
    /// [`max_tokens`]: Prompt::max_tokens
    /// [`StopReason`]: crate::response::StopReason
    /// [`MaxTokens`]: crate::response::StopReason::MaxTokens
    /// [`response::Message::stop_reason`]: crate::response::Message::stop_reason
    pub fn max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    /// Replace the [`metadata`] from an iterable of key-value pairs.
    /// The values must be serializable to JSON. To add a single pair, use
    /// [`add_metadata`].
    ///
    /// [`metadata`]: Prompt::metadata
    /// [`add_metadata`]: Prompt::add_metadata
    pub fn metadata<S, V, Vs>(
        mut self,
        metadata: Vs,
    ) -> Result<Self, serde_json::Error>
    where
        S: Into<String>,
        V: Serialize,
        Vs: IntoIterator<Item = (S, V)>,
    {
        let mut map = serde_json::Map::new();

        for (k, v) in metadata {
            map.insert(k.into(), serde_json::to_value(v)?);
        }

        self.metadata = map;

        Ok(self)
    }

    /// Insert a key-value pair into the metadata. Replace the value if the key
    /// already exists.
    pub fn add_metadata<S, V>(
        mut self,
        key: S,
        value: V,
    ) -> Result<Self, serde_json::Error>
    where
        S: Into<String>,
        V: Serialize,
    {
        self.metadata
            .insert(key.into(), serde_json::to_value(value)?);
        Ok(self)
    }

    /// Set the [`stop_sequences`]. If one is generated, the completion will
    /// stop with [`StopReason::StopSequence`] in the
    /// [`response::Message::stop_reason`]. A whitespace-only sequence is a
    /// 400 (see the [field](Self#structfield.stop_sequences)).
    ///
    /// [`stop_sequences`]: Prompt::stop_sequences
    /// [`StopReason::StopSequence`]: crate::response::StopReason::StopSequence
    /// [`response::Message::stop_reason`]: crate::response::Message::stop_reason
    pub fn stop_sequences<S, Ss>(mut self, stop_sequences: Ss) -> Self
    where
        S: Into<Cow<'static, str>>,
        Ss: IntoIterator<Item = S>,
    {
        self.stop_sequences =
            Some(stop_sequences.into_iter().map(Into::into).collect());
        self
    }

    /// Add a stop sequence to [`stop_sequences`]. If one is generated, the
    /// completion will stop with [`StopReason::StopSequence`] in the
    /// [`response::Message::stop_reason`].
    ///
    /// [`stop_sequences`]: Prompt::stop_sequences
    /// [`StopReason::StopSequence`]: crate::response::StopReason::StopSequence
    /// [`response::Message::stop_reason`]: crate::response::Message::stop_reason
    pub fn add_stop_sequence<S>(mut self, stop_sequence: S) -> Self
    where
        S: Into<Cow<'static, str>>,
    {
        self.stop_sequences
            .get_or_insert_with(Default::default)
            .push(stop_sequence.into());
        self
    }

    /// Extend the [`stop_sequences`] from an iterable. If one is generated, the
    /// completion will stop with [`StopReason::StopSequence`] in the
    /// [`response::Message::stop_reason`].
    ///
    /// [`stop_sequences`]: Prompt::stop_sequences
    /// [`StopReason::StopSequence`]: crate::response::StopReason::StopSequence
    /// [`response::Message::stop_reason`]: crate::response::Message::stop_reason
    pub fn add_stop_sequences<S, Ss>(mut self, stop_sequences: Ss) -> Self
    where
        S: Into<Cow<'static, str>>,
        Ss: IntoIterator<Item = S>,
    {
        self.stop_sequences
            .get_or_insert_with(Default::default)
            .extend(stop_sequences.into_iter().map(Into::into));
        self
    }

    /// Replace the [`system`] prompt [`Content`]. This is content that the
    /// model will give special attention to. Instructions should be placed
    /// here. To append a [`Block`], use [`add_system`].
    ///
    /// [`system`]: Prompt::system
    /// [`Block`]: message::Block
    /// [`add_system`]: Prompt::add_system
    pub fn system<S>(mut self, system: S) -> Self
    where
        S: Into<message::Content>,
    {
        self.system = Some(system.into());
        self
    }

    /// Add a [`Block`] to the [`system`] prompt [`Content`]. If there is no
    /// [`system`] prompt, one will be created with the supplied `block`.
    ///
    /// The API takes only text here, such as a [`str`] or a [`String`]: put
    /// images and documents in a user message.
    ///
    /// [`system`]: Prompt::system
    /// [`Block`]: message::Block
    pub fn add_system<B>(mut self, block: B) -> Self
    where
        B: Into<message::Block>,
    {
        match self.system {
            Some(mut content) => {
                content.push(block);
                self.system = Some(content);
            }
            None => {
                self.system = Some(Content(vec![block.into()]));
            }
        }
        self
    }

    /// Set the [`temperature`] — accepts a bare `f32` or [`None`] to use the
    /// default. Current Claude models reject any other value, and API version
    /// 2026-10-21 rejects the parameter itself, so a client on that
    /// [`ApiVersion`] refuses to send it; other servers that speak this API
    /// still honor it. It is omitted from the wire when unset.
    ///
    /// [`ApiVersion`]: crate::ApiVersion
    /// [`temperature`]: Prompt::temperature
    pub fn temperature(mut self, temperature: impl Into<Option<f32>>) -> Self {
        self.temperature = temperature.into();
        self
    }

    /// Set the [`service_tier`] (capacity tier) for the request.
    ///
    /// [`service_tier`]: Prompt::service_tier
    pub fn service_tier(mut self, tier: ServiceTier) -> Self {
        self.service_tier = Some(tier);
        self
    }

    /// Set the [`inference_geo`] (region constraint) for the request.
    ///
    /// [`inference_geo`]: Prompt::inference_geo
    pub fn inference_geo(mut self, geo: InferenceGeo) -> Self {
        self.inference_geo = Some(geo);
        self
    }

    /// Set who pays for the request, e.g. [`BillTo::UserProfile`]. Needs
    /// [`Beta::UserProfilesBilling`].
    ///
    /// ```rust,no_run
    /// # use misanthropic::{Beta, Prompt, prompt::BillTo};
    /// # #[cfg(feature = "client")]
    /// # async fn bill(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// let prompt = Prompt::user("Hi!").billing_policy(BillTo::UserProfile);
    /// let reply = client
    ///     .beta(Beta::UserProfilesBilling)
    ///     .user_profile_id("uprof_011CZkZCu8hGbp5mYRQgUmz9")
    ///     .message(&prompt)
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`Beta::UserProfilesBilling`]: crate::Beta::UserProfilesBilling
    pub fn billing_policy(mut self, policy: impl Into<BillingPolicy>) -> Self {
        self.billing_policy = Some(policy.into());
        self
    }

    /// Set the code execution [`Container`]: an id or a [`response`]'s
    /// container to reuse, a [`Skill`] to load, or a [`Container`] with both.
    ///
    /// [`response`]: crate::response::Message::container
    pub fn container(mut self, container: impl Into<Container>) -> Self {
        self.container = Some(container.into());
        self
    }

    /// Set the inference [`Speed`], e.g. [`Speed::Fast`].
    pub fn speed(mut self, speed: Speed) -> Self {
        self.speed = Some(speed);
        self
    }

    /// Ask the API why the prompt cache missed, compared to the request that
    /// `previous` (a response or its id) answered. Pass
    /// [`Diagnostics::default`] on the first turn.
    pub fn diagnostics(mut self, previous: impl Into<Diagnostics>) -> Self {
        self.diagnostics = Some(previous.into());
        self
    }

    /// Set the [`tool::Choice`]. This constrains how the model uses tools.
    ///
    /// [`tool::Choice`]: crate::tool::Choice
    pub fn tool_choice(mut self, choice: tool::Choice) -> Self {
        self.tool_choice = Some(choice);
        self
    }

    /// Set the available [`tools`] — each item anything [`Into`] a
    /// [`MethodDef`], like [`add_tool`], so it composes with a [`Tool`]'s
    /// [`definitions`] and server defs survive as-is. When the [`Model`] uses
    /// a [`Tool`], the [`StopReason`] will be [`ToolUse`] in the
    /// [`response::Message::stop_reason`] and the final [`Content`] [`Block`]
    /// will be [`Block::ToolUse`] with a unique [`tool::Use::id`].
    ///
    /// The response may then be provided in a [`Message`] with a [`Role`] of
    /// [`User`] and [`Content`] [`Block`] of [`tool::Result`] with matching
    /// [`tool_use_id`] to the [`tool::Use::id`].
    ///
    /// For a fallible version, see [`try_tools`].
    ///
    /// [`tools`]: Prompt::tools
    /// [`add_tool`]: Prompt::add_tool
    /// [`MethodDef`]: crate::tool::MethodDef
    /// [`definitions`]: crate::Tool::definitions
    /// [`Model`]: crate::model::Model
    /// [`Tool`]: crate::Tool
    /// [`StopReason`]: crate::response::StopReason
    /// [`ToolUse`]: crate::response::StopReason::ToolUse
    /// [`response::Message::stop_reason`]: crate::response::Message::stop_reason
    /// [`Block::ToolUse`]: crate::prompt::message::Block::ToolUse
    /// [`Role`]: crate::prompt::message::Role
    /// [`User`]: crate::prompt::message::Role::User
    /// [`Block`]: crate::prompt::message::Block
    /// [`tool_use_id`]: tool::Result::tool_use_id
    /// [`try_tools`]: Prompt::try_tools
    pub fn tools<T, Ts>(mut self, tools: Ts) -> Self
    where
        T: Into<tool::MethodDef>,
        Ts: IntoIterator<Item = T>,
    {
        self.tools = Some(tools.into_iter().map(Into::into).collect());
        self
    }

    /// Try to set the [`tools`]. When the [`Model`] uses a [`Tool`], the
    /// [`StopReason`] will be [`ToolUse`] in the
    /// [`response::Message::stop_reason`] and the final [`Content`] [`Block`]
    /// will be [`Block::ToolUse`] with a unique [`tool::Use::id`].
    ///
    /// The response may then be provided in a [`Message`] with a [`Role`] of
    /// [`User`] and [`Content`] [`Block`] of [`tool::Result`] with matching
    /// [`tool_use_id`] to the [`tool::Use::id`].
    ///
    /// [`tools`]: Prompt::tools
    /// [`Model`]: crate::model::Model
    /// [`Tool`]: crate::Tool
    /// [`StopReason`]: crate::response::StopReason
    /// [`ToolUse`]: crate::response::StopReason::ToolUse
    /// [`response::Message::stop_reason`]: crate::response::Message::stop_reason
    /// [`Block::ToolUse`]: message::Block::ToolUse
    /// [`id`]: crate::tool::Use::id
    /// [`Role`]: message::Role
    /// [`User`]: message::Role::User
    /// [`Block`]: message::Block
    /// [`ToolResult`]: message::Block::ToolResult
    /// [`tool_use_id`]: crate::tool::Result::tool_use_id
    pub fn try_tools<T, E, Ts>(mut self, tools: Ts) -> Result<Self, E>
    where
        T: TryInto<CustomMethodDef, Error = E>,
        Ts: IntoIterator<Item = T>,
    {
        self.tools = Some(
            tools
                .into_iter()
                .map(|t| t.try_into().map(tool::MethodDef::Custom))
                .collect::<Result<_, _>>()?,
        );
        Ok(self)
    }

    /// Add a tool to the request — anything [`Into`] a [`MethodDef`]: a
    /// [`CustomMethodDef`], a [`ServerMethodDef`] or one of their configs (e.g.
    /// [`WebSearch`]), or (with the `memory` feature) a memory tool. The right
    /// [`MethodDef`] variant is chosen for you.
    ///
    /// ```
    /// # use misanthropic::{Prompt, tool::{CustomMethodDef, WebSearch}};
    /// let prompt = Prompt::default()
    ///     .add_tool(CustomMethodDef::simple("get_weather", "Get the weather."))
    ///     .add_tool(WebSearch::default().max_uses(5));
    /// ```
    ///
    /// [`WebSearch`]: crate::tool::WebSearch
    /// [`MethodDef`]: crate::tool::MethodDef
    /// [`CustomMethodDef`]: crate::tool::CustomMethodDef
    /// [`ServerMethodDef`]: crate::tool::ServerMethodDef
    pub fn add_tool<T>(mut self, tool: T) -> Self
    where
        T: Into<tool::MethodDef>,
    {
        self.tools
            .get_or_insert_with(Default::default)
            .push(tool.into());
        self
    }

    /// Try to add a custom tool to the request. Returns an error if the value
    /// cannot be converted into a [`CustomMethodDef`].
    pub fn try_add_tool<T, E>(mut self, tool: T) -> Result<Self, E>
    where
        T: TryInto<CustomMethodDef, Error = E>,
    {
        self.tools
            .get_or_insert_with(Default::default)
            .push(tool::MethodDef::Custom(tool.try_into()?));
        Ok(self)
    }

    /// Add several tools at once — the plural of [`add_tool`]. Each item is
    /// anything [`Into`] a [`MethodDef`], so this composes with a tool's
    /// [`definitions`] just as well as with hand-built [`CustomMethodDef`]s:
    ///
    /// ```
    /// # use misanthropic::{Prompt, tool::CustomMethodDef};
    /// let prompt = Prompt::default().add_tools([
    ///     CustomMethodDef::simple("get_weather", "Get the weather."),
    ///     CustomMethodDef::simple("get_time", "Get the time."),
    /// ]);
    /// ```
    ///
    /// [`add_tool`]: Self::add_tool
    /// [`MethodDef`]: crate::tool::MethodDef
    /// [`definitions`]: crate::Tool::definitions
    pub fn add_tools<T, Ts>(mut self, tools: Ts) -> Self
    where
        T: Into<tool::MethodDef>,
        Ts: IntoIterator<Item = T>,
    {
        self.tools
            .get_or_insert_with(Default::default)
            .extend(tools.into_iter().map(Into::into));
        self
    }

    /// Add a remote [`McpServer`] for the API to connect to (the [MCP
    /// connector]). Add its [`McpToolset`] with [`add_tool`], and send
    /// [`Beta::McpClient20261121`].
    ///
    /// ```
    /// # use misanthropic::{Prompt, tool::{McpServer, McpToolset}};
    /// let prompt = Prompt::default()
    ///     .add_mcp_server(McpServer::new("wiki", "https://mcp.example.com/mcp"))
    ///     .add_tool(McpToolset::new("wiki"));
    /// ```
    ///
    /// [MCP connector]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector>
    /// [`McpServer`]: tool::McpServer
    /// [`McpToolset`]: tool::McpToolset
    /// [`add_tool`]: Self::add_tool
    /// [`Beta::McpClient20261121`]: crate::Beta::McpClient20261121
    pub fn add_mcp_server(mut self, server: tool::McpServer) -> Self {
        self.mcp_servers.get_or_insert_default().push(server);
        self
    }

    /// Replace the [`mcp_servers`](Self#structfield.mcp_servers) (at most 20).
    /// To append one, use [`add_mcp_server`](Self::add_mcp_server).
    pub fn mcp_servers(
        mut self,
        servers: impl IntoIterator<Item = tool::McpServer>,
    ) -> Self {
        self.mcp_servers = Some(servers.into_iter().collect());
        self
    }

    /// Drop the [`authorization_token`] of every MCP server, as if they had
    /// none. To save a [`Prompt`] there is no need to: a token is [not
    /// serialized](crate::key::Token), and what stands in for it says that
    /// there was one, which this doesn't.
    ///
    /// ```
    /// # use misanthropic::{Prompt, tool::McpServer};
    /// # let token = String::from("not-a-token");
    /// # let prompt = Prompt::default().add_mcp_server(
    /// #     McpServer::new("wiki", "https://mcp.example.com/mcp")
    /// #         .authorization_token(token),
    /// # );
    /// let mut public = prompt.clone();
    /// public.forget_mcp_tokens();
    /// assert!(!serde_json::to_string(&public)?.contains("authorization_token"));
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    ///
    /// [`authorization_token`]: tool::McpServer::authorization_token
    pub fn forget_mcp_tokens(&mut self) -> &mut Self {
        for server in self.mcp_servers.iter_mut().flatten() {
            server.authorization_token = None;
        }
        self
    }

    /// Register every [`MethodDef`] a [`Tool`] exposes through its
    /// [`definitions`] — the one-liner for the common case of handing the
    /// model a typed tool:
    ///
    /// ```no_run
    /// # use misanthropic::{Prompt, Tool};
    /// # fn demo(weather: &impl Tool) {
    /// let prompt = Prompt::default().register_tool(weather);
    /// # }
    /// ```
    ///
    /// Unlike [`add_tools`](Self::add_tools), this preserves each def's variant:
    /// a tool that contributes a [`Server`] def (e.g. the client-executed
    /// `memory` backend) installs it as-is rather than forcing it into
    /// [`Custom`].
    ///
    /// [`Tool`]: crate::Tool
    /// [`definitions`]: crate::Tool::definitions
    /// [`MethodDef`]: crate::tool::MethodDef
    /// [`Server`]: crate::tool::MethodDef::Server
    /// [`Custom`]: crate::tool::MethodDef::Custom
    pub fn register_tool<T>(mut self, tool: &T) -> Self
    where
        T: tool::Tool + ?Sized,
    {
        self.tools
            .get_or_insert_with(Default::default)
            .extend(tool.definitions());
        self
    }

    /// Mark every custom tool's [`CustomMethodDef`] as
    /// [`defer_loading`](CustomMethodDef::defer_loading), so the API loads their
    /// schemas only when the model discovers them through the [tool-search
    /// tool](tool::ServerMethodDef::tool_search_regex). Server tools are left
    /// untouched: each config has its own `defer_loading`.
    ///
    /// The Messages API requires at least one non-deferred tool (but for a
    /// conversation that [adds one](SystemMessage::add_tool)), so pair this
    /// with a tool-search server tool — which stays non-deferred and gives the
    /// model a way to find the deferred ones:
    ///
    /// ```
    /// # use misanthropic::{Prompt, tool::{CustomMethodDef, ServerMethodDef}};
    /// let prompt = Prompt::default()
    ///     .add_tool(CustomMethodDef::simple("get_weather", "Get the weather."))
    ///     .add_tool(ServerMethodDef::tool_search_regex())
    ///     .defer_tools();
    /// ```
    pub fn defer_tools(mut self) -> Self {
        if let Some(methods) = self.tools.as_mut() {
            for method in methods
                .iter_mut()
                .filter_map(tool::MethodDef::as_method_mut)
            {
                method.defer_loading = Some(true);
            }
        }
        self
    }

    // No extend for tools because it's not very common or useful. If somebody
    // really wants this they can submit a PR.

    /// Set the top K tokens to consider for each token — accepts a bare
    /// [`NonZeroU16`] or `None` for the default. Rejected upstream like
    /// [`temperature`], but kept for other servers.
    ///
    /// [`temperature`]: Prompt::temperature
    pub fn top_k(mut self, top_k: impl Into<Option<NonZeroU16>>) -> Self {
        self.top_k = top_k.into();
        self
    }

    /// Set the top P for nucleus sampling — accepts a bare `f32` or [`None`]
    /// for the default. Rejected upstream like [`temperature`], but kept
    /// for other servers.
    ///
    /// [`temperature`]: Prompt::temperature
    pub fn top_p(mut self, top_p: impl Into<Option<f32>>) -> Self {
        self.top_p = top_p.into();
        self
    }

    /// Set the [`Thinking`] support.
    pub fn thinking(mut self, thinking: Thinking) -> Self {
        self.thinking = Some(thinking);
        self
    }

    /// Set [`output_config`] wholesale. See [`OutputConfig`] for construction
    /// helpers ([`OutputConfig::json_schema`], [`OutputConfig::for_type`],
    /// [`OutputConfig::effort`]).
    ///
    /// Unlike the granular [`json_schema`] / [`structured_output`] / [`effort`]
    /// builders — which each touch a single knob and preserve the rest — this
    /// **replaces** any existing config. Reach for it when you want exact
    /// control; otherwise prefer the granular setters so format and effort
    /// compose.
    ///
    /// [`output_config`]: Prompt::output_config
    /// [`json_schema`]: Prompt::json_schema
    /// [`structured_output`]: Prompt::structured_output
    /// [`effort`]: Prompt::effort
    pub fn output_config<C>(mut self, config: C) -> Self
    where
        C: Into<OutputConfig>,
    {
        self.output_config = Some(config.into());
        self
    }

    /// Merge `config`'s set fields into [`output_config`], preserving any knob
    /// it leaves unset.
    ///
    /// [`output_config`]: Prompt::output_config
    fn merge_output_config(&mut self, config: OutputConfig) {
        match &mut self.output_config {
            Some(existing) => existing.overlay(config),
            none => *none = Some(config),
        }
    }

    /// Sugar: constrain output to a raw [JSON Schema] value, preserving any
    /// [`effort`](Self::effort) already set.
    ///
    /// [JSON Schema]: <https://json-schema.org/>
    pub fn json_schema(mut self, schema: serde_json::Value) -> Self {
        self.merge_output_config(OutputConfig::json_schema(schema));
        self
    }

    /// Sugar: constrain output to the schema derived from `T`, preserving any
    /// [`effort`](Self::effort) already set.
    pub fn structured_output<T: schemars::JsonSchema>(mut self) -> Self {
        self.merge_output_config(OutputConfig::for_type::<T>());
        self
    }

    /// Set the [`Effort`] the model spends — text, tool calls, and thinking —
    /// preserving any output [`format`] already set. The recommended
    /// thinking-depth control on Claude 4 when paired with
    /// [`Thinking::adaptive`]; no beta header required.
    ///
    /// [`format`]: OutputConfig::format
    /// [`Thinking::adaptive`]: crate::prompt::Thinking::adaptive
    pub fn effort(mut self, effort: Effort) -> Self {
        self.merge_output_config(OutputConfig::effort(effort));
        self
    }

    /// Set [`context_management`], replacing any: one [`ContextEdit`] (such as
    /// [`ClearToolUses`]) or a whole [`ContextManagement`]. To add another
    /// edit, use [`add_context_edit`].
    ///
    /// ```
    /// use misanthropic::{Prompt, prompt::{ClearThinking, ClearToolUses}};
    ///
    /// let prompt = Prompt::default()
    ///     .context_management(ClearToolUses::default().keep(3))
    ///     .add_context_edit(ClearThinking::default().keep(2));
    /// ```
    ///
    /// [`context_management`]: Prompt#structfield.context_management
    /// [`add_context_edit`]: Prompt::add_context_edit
    pub fn context_management(
        mut self,
        config: impl Into<ContextManagement>,
    ) -> Self {
        self.context_management = Some(config.into());
        self
    }

    /// Add an edit to [`context_management`], replacing one of the same
    /// strategy (see [`ContextManagement::edit`]).
    ///
    /// [`context_management`]: Prompt#structfield.context_management
    pub fn add_context_edit(mut self, edit: impl Into<ContextEdit>) -> Self {
        self.context_management
            .get_or_insert_with(Default::default)
            .push(edit);
        self
    }

    /// Ask for a summary of the messages instead of a reply. See
    /// [`Compaction`] for how to swap it in.
    pub fn compaction(mut self, compaction: Compaction) -> Self {
        self.compaction = Some(compaction);
        self
    }

    /// Set the advisory [`TaskBudget`] for the whole agentic loop, preserving
    /// the rest of the [`output_config`]. Needs
    /// [`Beta::TaskBudgets`](crate::Beta::TaskBudgets).
    ///
    /// [`output_config`]: Prompt::output_config
    pub fn task_budget(mut self, budget: impl Into<TaskBudget>) -> Self {
        self.merge_output_config(budget.into().into());
        self
    }

    /// Append schema-conformant few-shot examples for structured output.
    ///
    /// Each `(input, output)` pair becomes a [`Role::User`](message::Role::User)
    /// turn followed by a [`Role::Assistant`](message::Role::Assistant) turn
    /// whose single text block is `output` serialized
    /// to JSON — exactly the form the model emits under [`output_config`]. One
    /// or two well-populated exemplars before the real prompt nudge the model
    /// toward the desired depth of field population.
    ///
    /// The exemplar type `A` is also the *schema* type: this sets
    /// [`output_config`]'s [`format`] from `A`'s schema (via
    /// [`OutputConfig::for_type`]) — preserving any [`effort`] already set — so
    /// the constraint and the examples can never drift apart. Set any custom
    /// [`output_config`] / [`json_schema`] *after* this call if you need one.
    ///
    /// [`format`]: OutputConfig::format
    /// [`effort`]: Prompt::effort
    ///
    /// `U: Into<UserMessage>` accepts `&str`, `String`, or [`Content`] — so
    /// image exemplars (e.g. classification) work, not just text.
    ///
    /// # Errors
    /// - [`ExamplesError::Serialize`] if an exemplar will not serialize.
    /// - [`ExamplesError::TurnOrder`] if the first pair's user turn collides
    ///   with a preceding user turn.
    ///
    /// The prompt is gone then: to keep it, use [`push_examples`].
    ///
    /// [`push_examples`]: Prompt::push_examples
    /// [`output_config`]: Prompt::output_config
    /// [`json_schema`]: Prompt::json_schema
    pub fn add_examples<I, U, A>(
        mut self,
        examples: I,
    ) -> Result<Self, ExamplesError>
    where
        I: IntoIterator<Item = (U, A)>,
        U: Into<UserMessage>,
        A: Serialize + schemars::JsonSchema,
    {
        self.push_examples(examples)?;
        Ok(self)
    }

    /// Append schema-conformant few-shot examples in place. Like
    /// [`add_examples`] but `&mut`, for prompts already seated in a larger
    /// struct. On an error the prompt is left as it was.
    ///
    /// [`add_examples`]: Prompt::add_examples
    pub fn push_examples<I, U, A>(
        &mut self,
        examples: I,
    ) -> Result<&mut Self, ExamplesError>
    where
        I: IntoIterator<Item = (U, A)>,
        U: Into<UserMessage>,
        A: Serialize + schemars::JsonSchema,
    {
        // Serialize every exemplar first so a failure leaves the prompt
        // untouched, then push the flattened User/Assistant turns through the
        // turn-order check in one all-or-nothing batch.
        let pairs = examples
            .into_iter()
            .map(|(input, output)| {
                let user: UserMessage = input.into();
                let json = serde_json::to_string(&output)?;
                Ok([user.into(), AssistantMessage::text(json).into()])
            })
            .collect::<Result<Vec<[Message; 2]>, serde_json::Error>>()?;

        self.push_messages(pairs.into_iter().flatten())?;
        self.merge_output_config(OutputConfig::for_type::<A>());

        Ok(self)
    }

    /// Add a 5-minute cache breakpoint at the end of the prompt: the last
    /// block of the last message, else of [`system`], else the last of
    /// [`tools`] that isn't [deferred](Self::defer_tools).
    ///
    /// # Notes
    /// * Cache breakpoints apply to the full prefix in the order of [`tools`],
    ///   [`system`], and [`messages`]. To effectively use this method, call it
    ///   after setting [`tools`] and [`system`] if you have no examples or
    ///   after setting [`messages`] if you do.
    /// * The prefix must reach the model's minimum cacheable length or
    ///   nothing is cached, silently: from 512 tokens (Opus 5.5) up to 4096
    ///   (Haiku 4.5, Opus 4.5 and 4.6). See [prompt caching].
    /// * Calling it every turn is safe: like [`cache_windowed`], it never
    ///   takes the request past Anthropic's 4-marker limit. The marker it
    ///   places at the end always stays — it is what the next request hits
    ///   — and the rest of the budget goes to 1-hour message markers, then
    ///   the newest 5-minute ones, so it evicts the oldest 5-minute markers
    ///   first and, when only 1-hour ones are left, the oldest of those. It
    ///   places nothing when `tools`, `system` and the automatic slot hold
    ///   every slot.
    /// * It never builds a request [`check_cache`] refuses. Under a 1-hour
    ///   marker at or after the end (a 1-hour [`auto_cache_1h`] slot, say) a
    ///   5-minute one would be a 400 and adds nothing — the 1-hour entry
    ///   caches that prefix already, for longer — so none is placed.
    ///
    /// [`tools`]: Prompt::tools
    /// [`system`]: Prompt::system
    /// [`messages`]: Prompt::messages
    /// [`cache_windowed`]: Prompt::cache_windowed
    /// [`check_cache`]: Prompt::check_cache
    /// [`auto_cache_1h`]: Prompt::auto_cache_1h
    /// [prompt caching]: <https://docs.anthropic.com/en/docs/build-with-claude/prompt-caching>
    pub fn cache(mut self) -> Self {
        let plan = self.plan_end(CacheControl::ephemeral());
        self.apply(plan);
        self
    }

    /// [`cache`](Prompt::cache) with a 1-hour TTL, for when the priming
    /// write and the requests that read it may be more than 5 minutes apart.
    ///
    /// # Errors
    /// [`CacheError`] if a 5-minute marker would come before it — see
    /// [`check_cache`](Prompt::check_cache). Place 1-hour markers first.
    pub fn cache_1h(self) -> Result<Self, CacheError> {
        self.cache_with(CacheControl::one_hour())
    }

    /// [`cache`](Prompt::cache) with a caller-provided [`CacheControl`],
    /// which replaces a marker already at the end.
    ///
    /// # Errors
    /// [`CacheError`] if the request would break a rule
    /// [`check_cache`](Prompt::check_cache) enforces.
    pub fn cache_with(
        mut self,
        cache_control: CacheControl,
    ) -> Result<Self, CacheError> {
        let plan = self.plan_end(cache_control).checked()?;
        self.apply(plan);
        Ok(self)
    }

    /// Plan a marker at the end (see [`Self::cache`]). A marker outside
    /// `messages` can't make room by evicting, so it needs a free slot or a
    /// block already marked.
    fn plan_end(&self, cache_control: CacheControl) -> Plan {
        let last = self.messages.len().checked_sub(1);
        // `settled` gives back one that takes no marker if none does. Either
        // way it is `last` or an index before it, so in range.
        let last = last.map(|last| self.settled(last)).filter(|&last| {
            let last = &self.messages[last];
            !last.is_directive() && !last.is_turn_scoped()
        });
        if let Some(last) = last {
            let end = self.message_end(last);
            return self.plan(end, cache_control, &[last]);
        }

        // In range, both: `i` is found in what it indexes.
        let end = match &self.system {
            Some(system) => {
                let i = system.auto_cache_index();
                let at = |i| Breakpoint::Block(BlockIndex::System(i));
                i.map(|i| (at(i), system[i].is_cached()))
            }
            None => self.tools.as_ref().and_then(|tools| {
                let i =
                    tools.iter().rposition(|t| !tool_change::is_deferred(t))?;
                Some((Breakpoint::Tool(i), tools[i].is_cached()))
            }),
        };
        let free = self.cache_markers() < MAX_CACHE_CONTROLS_PER_REQUEST;
        let end = end.filter(|&(_, marked)| free || marked);
        self.plan(end.map(|(at, _)| at), cache_control, &[])
    }

    /// Plan a marker on the last block that takes one, for a
    /// [pre-warm](Self::prewarm): the next request's lookback finds it there.
    /// Unlike [`Self::plan_end`], it goes on past a block that doesn't.
    fn plan_shared_end(&self, cache_control: CacheControl) -> Plan {
        use message::Block;

        // The API refuses a marker on empty text.
        let takes = |block: &Block| {
            block.takes_auto_cache()
                && !matches!(block, Block::Text { text, .. } if text.is_empty())
        };
        let last = |content: &Content| content.iter().rposition(takes);
        let in_messages = || {
            let messages = self.messages.iter().enumerate().rev();
            messages.filter(|(_, m)| !m.is_turn_scoped()).find_map(
                |(m, message)| {
                    let b = last(&message.content)?;
                    Some(Breakpoint::Block(BlockIndex::Message((m, b))))
                },
            )
        };
        let in_system = || {
            let i = last(self.system.as_ref()?)?;
            Some(Breakpoint::Block(BlockIndex::System(i)))
        };
        let in_tools = || {
            let tools = self.tools.as_ref()?;
            let i = tools.iter().rposition(|t| !tool_change::is_deferred(t))?;
            Some(Breakpoint::Tool(i))
        };
        let end = in_messages().or_else(in_system).or_else(in_tools);
        let keep = match end {
            Some(Breakpoint::Block(BlockIndex::Message((m, _)))) => vec![m],
            _ => vec![],
        };
        self.plan(end, cache_control, &keep)
    }

    /// Enable [automatic prompt caching] with the default 5-minute TTL: the
    /// API places the breakpoint on the last cacheable block server-side, at
    /// request time. Prefer this over [`Self::cache`] for growing
    /// conversations — the breakpoint follows the end of the prompt across
    /// requests instead of going stale where it was stamped. Keep
    /// [`Self::cache`] when a breakpoint must sit at a *specific* position
    /// (e.g. the end of a fixed prefix followed by a varying suffix, or
    /// multiple deliberate breakpoints).
    ///
    /// Prefixes below the model's minimum cacheable length are silently not
    /// cached — no error, just a zero `cache_creation_input_tokens`.
    ///
    /// The automatic slot is one of the request's 4 markers, even when the
    /// last block is marked too; if all 4 are already placed, a message
    /// marker makes way for it, as for [`cache`](Prompt::cache).
    ///
    /// # Errors
    /// [`CacheError::AutoMismatch`] when the last block carries a 1-hour
    /// marker: the slot lands on it, and their TTLs must match.
    ///
    /// [automatic prompt caching]: <https://docs.anthropic.com/en/docs/build-with-claude/prompt-caching>
    pub fn auto_cache(self) -> Result<Self, CacheError> {
        self.auto_cache_with(CacheControl::ephemeral())
    }

    /// [`Self::auto_cache`] with a 1-hour TTL — see
    /// [`CacheControl::one_hour`] for when the longer window pays for its
    /// doubled write cost.
    ///
    /// # Errors
    /// [`CacheError`] when any 5-minute marker is placed: the automatic
    /// slot is read last, and a 1-hour marker may not follow a 5-minute one.
    pub fn auto_cache_1h(self) -> Result<Self, CacheError> {
        self.auto_cache_with(CacheControl::one_hour())
    }

    /// [`Self::auto_cache`] with a caller-provided [`CacheControl`].
    ///
    /// # Errors
    /// [`CacheError`] if the request would break a rule
    /// [`check_cache`](Prompt::check_cache) enforces.
    pub fn auto_cache_with(
        mut self,
        cache_control: CacheControl,
    ) -> Result<Self, CacheError> {
        self.set_auto_cache(cache_control)?;
        Ok(self)
    }

    /// [`Self::auto_cache_with`] in place; the prompt is unchanged on error.
    pub(crate) fn set_auto_cache(
        &mut self,
        cache_control: CacheControl,
    ) -> Result<(), CacheError> {
        let plan = self.plan([Breakpoint::Auto], cache_control, &[]);
        self.apply(plan.checked()?);
        Ok(())
    }

    /// [`Self::set_auto_cache`] for a request whose end is still to be
    /// seated — a driver's, before its first beat. Where the slot lands, and
    /// so whether it matches a marker there, isn't known yet: that rule is
    /// left to [`check_cache`](Prompt::check_cache) before the request goes.
    #[cfg(feature = "chat")]
    pub(crate) fn set_auto_cache_unlanded(
        &mut self,
        cache_control: CacheControl,
    ) -> Result<(), CacheError> {
        let plan = self.plan([Breakpoint::Auto], cache_control, &[]);
        self.apply(plan.unlanded().checked()?);
        Ok(())
    }

    /// This prompt as a cache [pre-warm]: a request for no output
    /// ([`max_tokens`] 0), which only writes the cache at the prompt's
    /// markers, so that the first real request reads it. The prompt itself is
    /// left as it is, to send later.
    ///
    /// ```no_run
    /// # #[cfg(feature = "client")]
    /// # async fn run(
    /// #     client: misanthropic::Client,
    /// # ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// use misanthropic::{CachedPrompt, Prompt};
    ///
    /// let mut chat = CachedPrompt::cached(
    ///     Prompt::default().system("<a long manual>"),
    /// );
    /// // At startup, and then at least every 5 minutes (the cache's TTL):
    /// let warm = client.message(chat.prewarm()?).await?;
    /// println!("{:?} written", warm.usage.cache_creation_input_tokens);
    ///
    /// // When somebody asks:
    /// chat.push_message(misanthropic::prompt::UserMessage::from("Hi!"))?;
    /// let reply = client.message(&chat).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The request must end in a turn for the model to answer, so a prompt
    /// that has none gets a placeholder. An [automatic](Self::auto_cache)
    /// breakpoint would land on that, so it is placed on the last block before
    /// it that takes one instead. No other marker is added. Tokens that are
    /// good for one request ([`fallback_credit_token`], [`resumption`]) are
    /// left out.
    ///
    /// While an [async call](crate::tool::Result#async-calls) runs, this keeps
    /// the cache warm: a [`running`](crate::tool::Result::running) result is an
    /// answer like any other. [Send it] for the prompt the model answered by
    /// calling [`Wait`](crate::tool::Wait), without that call.
    ///
    /// [Send it]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tools-with-other-features#prompt-caching>
    ///
    /// # Errors
    /// [`PrewarmError`], for a prompt that would warm nothing, continues a
    /// [thread](Self::on_thread), or ends in a turn that isn't over.
    ///
    /// The response has no content, and [`is_prewarm`] says so. It is billed
    /// as input and a cache write, like any request.
    ///
    /// # What the API refuses
    ///
    /// Zero [`max_tokens`] is a 400 with [`stream`], [`Thinking::enabled`]
    /// (adaptive thinking is fine), an [output format] or a [`tool_choice`]
    /// that forces a call, and an error in a [batch]. This leaves them set:
    /// most are rendered into the prompt, so changing them would warm a prefix
    /// the real request doesn't have.
    ///
    /// [pre-warm]: <https://platform.claude.com/docs/en/build-with-claude/prompt-caching#pre-warming-the-cache>
    /// [`max_tokens`]: Self#structfield.max_tokens
    /// [`fallback_credit_token`]: Self#structfield.fallback_credit_token
    /// [`resumption`]: Self#structfield.resumption
    /// [`is_prewarm`]: crate::response::Message::is_prewarm
    /// [`stream`]: crate::Client::stream
    /// [output format]: OutputConfig::format
    /// [`tool_choice`]: Self#structfield.tool_choice
    /// [batch]: crate::Client::batch
    pub fn prewarm(&self) -> Result<Self, PrewarmError> {
        if matches!(self.thread, Some(Thread::Continue { .. })) {
            return Err(PrewarmError::ThreadContinue);
        }
        let unanswered = self
            .last_turn()
            .into_iter()
            .filter(|turn| turn.role.is_assistant())
            .flat_map(|turn| turn.client_tool_use_ids());
        let calls: Vec<String> = unanswered
            .chain(self.unfinished_server_tool_uses())
            .map(String::from)
            .collect();
        if !calls.is_empty() {
            return Err(PrewarmError::Unfinished { calls });
        }
        let mut prompt = Self {
            max_tokens: 0,
            stream: None,
            fallback_credit_token: None,
            ..self.clone()
        };
        prompt.forget_resumption_token();

        let placeholder = Message::new(message::Role::User, "warmup");
        match prompt.last_turn() {
            // The user's, or a note after it: for the model to answer.
            Some(turn) if !turn.role.is_assistant() => {}
            _ => {
                if let Some(auto) = prompt.cache_control.take() {
                    let plan = prompt.plan_shared_end(auto);
                    prompt.apply(plan);
                }
                prompt.messages.push(placeholder);
            }
        }
        match prompt.cache_markers() {
            0 => Err(PrewarmError::NothingToCache),
            _ => Ok(prompt),
        }
    }

    /// Place `n` cache breakpoints in a rolling trailing window across
    /// `messages`, spaced 2 positions apart, then enforce the API's hard
    /// 4-marker budget by evicting older message-level breakpoints.
    ///
    /// The window lands on indices `[len-1, len-3, …, len-1 - 2(n-1)]`,
    /// skipping any position that would fall before message 0. A message that
    /// takes no marker ([turn-scoped], or only setting the effort) passes its
    /// place to the one before it. The 2-step spacing matches the typical "push
    /// assistant + push user_results per round" cadence: when this method is
    /// called again after another such pair is pushed, the new `len-1 - 2k`
    /// aligns with the previous call's `len-1 - 2(k-1)`, so an already-marked
    /// message gets re-marked (a no-op when present) rather than the marker
    /// jumping role.
    ///
    /// This pins the rolling window to the role of the trailing message at
    /// the *first* call's marker site. Subsequent calls in the same cadence
    /// keep the marker on the same role, which is what backends that key
    /// prefix re-use on the trailing-assistant render hash need to fire.
    ///
    /// # Budget enforcement
    ///
    /// Anthropic rejects a request with more than **4** `cache_control`
    /// markers (a 400, not a silent drop), counting each marked block across
    /// `tools` + `system` + `messages` plus the top-level automatic slot
    /// ([`auto_cache`](Prompt::auto_cache)). The markers outside `messages`
    /// are a fixed cost this method never touches; the window gets what is
    /// left, newest position first, and older message-level markers are
    /// evicted to fit. A prefix already holding all 4 leaves no room, so no
    /// message marker survives.
    ///
    /// A position already carrying a `cache_control` marker at its end is left
    /// alone (its existing TTL is preserved); only freshly marked positions
    /// take the requested `cache_control`. A marker further into the message
    /// doesn't cover its end, which is marked too, and goes first when the
    /// budget is short. Like [`cache`](Prompt::cache), a
    /// 5-minute position under a 1-hour marker at or after it is left
    /// unmarked, so this never builds a request
    /// [`check_cache`](Prompt::check_cache) refuses.
    ///
    /// # Typical usage
    ///
    /// Call [`cache`] once, before adding messages, to mark the `tools` /
    /// `system` prefix, then `cache_windowed(2)` after each tool-use round.
    /// With 1 prefix marker + 2 message markers this fits inside the 4-budget
    /// with one slot left over.
    ///
    /// Uses the default 5-minute ephemeral TTL. For 1-hour TTL use
    /// [`cache_windowed_1h`](Prompt::cache_windowed_1h), or pass
    /// an explicit [`CacheControl`] via
    /// [`cache_windowed_with`](Prompt::cache_windowed_with).
    ///
    /// [`cache`]: Prompt::cache
    /// [turn-scoped]: message::RoleMessage::is_turn_scoped
    pub fn cache_windowed(&mut self, n: usize) {
        let plan = self.plan_window(n, CacheControl::ephemeral());
        self.apply(plan);
    }

    /// Like [`cache_windowed`](Prompt::cache_windowed) but uses a 1-hour
    /// TTL on the new breakpoints.
    ///
    /// Useful when rounds may be separated by more than the default
    /// 5-minute window — for example, a human-driven deliberation loop
    /// where the operator reads each response before calling the next
    /// round.
    ///
    /// # Errors
    /// [`CacheError`] if a 5-minute marker would come before a new one;
    /// the prompt is unchanged.
    pub fn cache_windowed_1h(&mut self, n: usize) -> Result<(), CacheError> {
        self.cache_windowed_with(n, CacheControl::one_hour())
    }

    /// Like [`cache_windowed`](Prompt::cache_windowed) but lets the
    /// caller choose the [`CacheControl`] applied to freshly marked
    /// positions.
    ///
    /// Positions already carrying a marker at their end retain whatever `CacheControl`
    /// they were originally given. When the 4-marker budget forces
    /// eviction, the window slides: the marker at its newest position
    /// always stays — it is what the next request hits — then 5-minute
    /// message markers go before 1-hour ones, and within a TTL the oldest
    /// outside the window go first, then the window's own oldest positions.
    ///
    /// An evicted marker costs no cache hits while a kept marker sits within
    /// the API's lookback (about 20 blocks) after it and its entry is still
    /// alive: the entry outlives the marker on the server for its TTL
    /// (refreshed by each hit), and the lookback from the kept marker finds
    /// it. Further back, or once that TTL lapses, its prefix is written
    /// again. That is why 1-hour markers go last but for the newest: after
    /// a pause of more than five minutes, theirs are the entries left.
    ///
    /// # Errors
    /// [`CacheError`] if the request would break a rule
    /// [`check_cache`](Prompt::check_cache) enforces — say, 1-hour markers
    /// after 5-minute ones. The prompt is unchanged.
    pub fn cache_windowed_with(
        &mut self,
        n: usize,
        cache_control: CacheControl,
    ) -> Result<(), CacheError> {
        let plan = self.plan_window(n, cache_control).checked()?;
        self.apply(plan);
        Ok(())
    }

    /// Plan the window of [`Self::cache_windowed`]: up to `n` positions at
    /// the tail, spaced by 2 (`len-1, len-3, …`), newest first. A position
    /// already marked at its end keeps its TTL.
    fn plan_window(&self, n: usize, cache_control: CacheControl) -> Plan {
        self.plan_window_over(self.messages.len(), n, cache_control)
    }

    /// Whether [`cache_windowed_with`](Prompt::cache_windowed_with) could
    /// mark the assistant turn a request sent now gets back, once it is
    /// seated — the window a driver places after each assistant turn — so
    /// it can refuse before paying for the turn. Every rule is checked but
    /// the automatic slot's landing, which the turn's blocks decide.
    #[cfg(feature = "chat")]
    pub(crate) fn check_next_window(
        &self,
        n: usize,
        cache_control: CacheControl,
    ) -> Result<(), CacheError> {
        let len = self.next_turn() + 1;
        let plan = self.plan_window_over(len, n, cache_control);
        plan.unlanded().checked().map(drop)
    }

    /// Where the assistant turn a request sent now gets back is seated: it
    /// merges into an assistant tail (a continuation), else it is appended.
    #[cfg(feature = "chat")]
    fn next_turn(&self) -> usize {
        let tail = self.messages.last().map(|m| m.role);
        let merges = tail == Some(message::Role::Assistant);
        self.messages.len() - usize::from(merges)
    }

    /// [`Self::plan_window`] over `len` messages, those past the end yet to
    /// come: each is marked on its first block, standing in for its end.
    fn plan_window_over(
        &self,
        len: usize,
        n: usize,
        cache_control: CacheControl,
    ) -> Plan {
        let mut tail: Vec<usize> = (0..n)
            .map_while(|k| len.checked_sub(1 + 2 * k))
            .map(|m| self.settled(m))
            .collect();
        tail.dedup();
        let hour = matches!(cache_control.ttl(), message::CacheTtl::OneHour);
        let fresh = tail.iter().filter_map(|&m| match self.messages.get(m) {
            None => Some(Breakpoint::Block(BlockIndex::Message((m, 0)))),
            // Marked at its end is marked. A marker further in is left from
            // when that was the end (a paused turn its continuation merged
            // into), and caches nothing after it.
            Some(message) if message.content.is_cached_at_end() => None,
            // But a 1-hour marker can't follow a 5-minute one.
            Some(message) if hour && message.content.has_short_cache() => None,
            Some(_) => self.message_end(m),
        });
        self.plan(fresh, cache_control, &tail)
    }

    /// Apply a [`stream::Event`] to the [`Prompt`]. This is useful for
    /// appending to a [`Prompt`] in a streaming context.
    ///
    /// `message_start` pushes the response's turn; every event inside the
    /// response applies to that turn, so it must be the last message.
    ///
    /// # Errors
    /// An event the prompt can't take is refused, the prompt left as it was:
    /// - [`EmptyPrompt`] or [`ExpectedAssistant`] for an event inside a
    ///   response when the last message isn't the assistant turn
    ///   `message_start` opened (e.g. an event before `message_start`).
    /// - [`NoBlock`] for a delta or block stop when that turn has no blocks.
    /// - [`TooDeep`](ApplyEventError::TooDeep) for JSON nested too deep to be
    ///   loaded again.
    /// - [`UnexpectedIndex`] for a block event whose index isn't the next
    ///   block (a start) or the last one (a delta or a stop).
    /// - [`ResumedTurn`] for the `message_start` of a [resumed] turn whose
    ///   first blocks are already here, see below.
    /// - [`Delta`] when the delta doesn't fit the block, and
    ///   [`TurnOrderError`] when `message_start` can't follow the last message,
    ///   or `message_stop` ends a turn without the results of a server tool
    ///   that [waited] for it.
    ///
    /// [waited]: Self::unfinished_server_tool_uses
    ///
    /// # Unknown types
    /// An unknown block is a [`Block::Other`], which keeps every delta for
    /// it. An unknown delta for a text or a thought, which a prompt has no
    /// place for, is dropped with a warning (`log` feature). One for any other
    /// known block is an error, a tool call above all: from here as a
    /// [`Delta`], and from [`FilterExt::with_tool_use`] before it gets here.
    /// An unknown event is ignored: put [`FilterExt::deny_unknown`] before this to refuse them,
    /// or use [`FilterExt::with_message`], which keeps the deltas.
    ///
    /// [`Block::Other`]: message::Block::Other
    /// [`FilterExt::deny_unknown`]: stream::FilterExt::deny_unknown
    /// [`FilterExt::with_tool_use`]: stream::FilterExt::with_tool_use
    ///
    /// # Resumable turns
    /// A [`resumable`](Self::resumable) turn is one assistant message over
    /// several streams, each counting its blocks from 0 and ending in the
    /// token for the next, none of which a prompt can keep track of. Assemble
    /// each response with [`FilterExt::with_message`], and give it to
    /// [`Self::resume`], or to [`Self::seat`] once the turn is over.
    ///
    /// [`EmptyPrompt`]: ApplyEventError::EmptyPrompt
    /// [`ExpectedAssistant`]: ApplyEventError::ExpectedAssistant
    /// [`NoBlock`]: ApplyEventError::NoBlock
    /// [`UnexpectedIndex`]: ApplyEventError::UnexpectedIndex
    /// [`ResumedTurn`]: ApplyEventError::ResumedTurn
    /// [resumed]: Self::resume
    /// [`FilterExt::with_message`]: stream::FilterExt::with_message
    /// [`Delta`]: ApplyEventError::Delta
    /// [`TurnOrderError`]: ApplyEventError::TurnOrderError
    // `ApplyEventError` embeds the offending message/block (~216 B), so the
    // `Result<(), _>` is ~216 B. Permanent allow: boxing is breaking, this
    // isn't stored in bulk (an apply failure is fatal, only the last kept),
    // and a per-event move is negligible next to per-event JSON parsing.
    #[allow(clippy::result_large_err)]
    pub fn handle_stream_event(
        &mut self,
        event: stream::Event,
    ) -> Result<(), ApplyEventError> {
        use stream::Event;

        // Events that open the turn or don't touch it.
        let event = match event {
            Event::MessageStart { message } => {
                let resumes = self
                    .resumption
                    .as_ref()
                    .is_some_and(|r| r.token().is_some())
                    && self.last_turn().is_some_and(|m| m.role.is_assistant());
                if resumes {
                    cold_path();
                    return Err(ApplyEventError::ResumedTurn {
                        event: Event::MessageStart { message },
                    });
                }
                // The results a waiting server tool owes come in the blocks
                // that follow: `message_stop` looks for them.
                let owes = message.inner.content.is_empty()
                    && waiting_calls(&self.messages, self.is_resumable())
                        .is_some();
                if owes {
                    self.messages.push(message.into());
                } else {
                    self.push_message(message)?;
                }
                return Ok(());
            }
            Event::MessageStop => {
                if let Some((turn, history)) = self.messages.split_last()
                    && turn.role.is_assistant()
                {
                    check_waiting_calls(history, turn, self.is_resumable())?;
                }
                return Ok(());
            }
            Event::Ping
            | Event::MessageDelta { .. }
            // Of a type this crate doesn't know, so not a block's as far as
            // can be told.
            | Event::Other(_)
            // Synthetic and derived from deltas already applied below; the
            // element is part of the block's text/input, not its own block.
            | Event::JsonObject { .. } => {
                // Can't merge MessageDelta because a prompt contains
                // `prompt::Message` not `response::Message` which contains
                // `Usage`. But also I don't like throwing this away since it's
                // useful for debugging. Adding a field on the Prompt would be
                // messy because it's not part of the API. We'd need to test to
                // see if the API rejects it. I'm not writing two serialization
                // functions for this.
                return Ok(());
            }
            event => event,
        };

        // Before it is in the prompt. The turn has one level more around a
        // block than the event has.
        let depth = match &event {
            Event::Message { message } => {
                crate::utils::json_depth(&message.inner)
            }
            event => crate::utils::json_depth(event).saturating_add(1),
        };
        if depth > crate::utils::MAX_DEPTH {
            cold_path();
            return Err(ApplyEventError::TooDeep { event, depth });
        }
        // Nor a tool result, which is for user turns only.
        let turn: Option<Message> = match &event {
            Event::Message { message } => Some(message.inner.clone().into()),
            Event::ContentBlockStart { content_block, .. }
                if content_block.is_tool_result() =>
            {
                Some((message::Role::Assistant, [content_block.clone()]).into())
            }
            _ => None,
        };
        if let Some(turn) = turn {
            Self::check_results(&turn)?;
        }

        // Every other event applies to the turn `message_start` pushed.
        let last = match self.messages.last_mut() {
            Some(last) if last.role.is_assistant() => last,
            Some(last) => {
                cold_path();
                return Err(ApplyEventError::ExpectedAssistant {
                    event,
                    last: last.role,
                });
            }
            None => {
                cold_path();
                return Err(ApplyEventError::EmptyPrompt { event });
            }
        };
        // The index of the turn's last block, the one a delta or stop is for.
        let open = last.content.len().checked_sub(1);

        match event {
            Event::ContentBlockDelta {
                index,
                delta,
                replayed,
            } => match open {
                // An unknown delta for a block that is only shown: the turn
                // goes on without it. Any other block is acted on, and
                // refuses it below.
                Some(open)
                    if index == open
                        && matches!(delta, stream::Delta::Other(_))
                        && last
                            .content
                            .last()
                            .is_some_and(message::Block::is_only_shown) =>
                {
                    #[cfg(feature = "log")]
                    log::warn!(
                        "ignored an unknown content block delta: {delta:?}"
                    );
                }
                Some(open) if index == open => {
                    last.content.push_delta(delta)?
                }
                Some(max) => {
                    cold_path();
                    return Err(ApplyEventError::UnexpectedIndex {
                        event: Event::ContentBlockDelta {
                            index,
                            delta,
                            replayed,
                        },
                        actual: index,
                        max,
                    });
                }
                None => {
                    cold_path();
                    return Err(ApplyEventError::NoBlock {
                        event: Event::ContentBlockDelta {
                            index,
                            delta,
                            replayed,
                        },
                    });
                }
            },
            Event::ContentBlockStart {
                index,
                content_block,
            } => {
                let next = last.content.len();
                if index == next {
                    // It belongs pushed onto the end of the last message.
                    last.content.push(content_block);
                } else {
                    cold_path();
                    return Err(ApplyEventError::UnexpectedIndex {
                        event: Event::ContentBlockStart {
                            index,
                            content_block,
                        },
                        actual: index,
                        max: next,
                    });
                }
            }
            Event::ContentBlockStop { index, incomplete } => match open {
                // The last content block has the correct index. Unless it was
                // cut short, there is nothing to do here.
                Some(open) if index == open => {
                    if incomplete == Some(true) {
                        last.content.pop();
                    }
                }
                // Either Anthropic screwed up or somebody mutated the prompt
                // in between events.
                Some(max) => {
                    cold_path();
                    return Err(ApplyEventError::UnexpectedIndex {
                        event: Event::ContentBlockStop { index, incomplete },
                        actual: index,
                        max,
                    });
                }
                None => {
                    cold_path();
                    return Err(ApplyEventError::NoBlock {
                        event: Event::ContentBlockStop { index, incomplete },
                    });
                }
            },
            Event::Message { message } => {
                // The complete message should be identical to the last message
                // or there is a logic error in the caller.
                *last = message.inner.into();
            }
            // An assembled call, whose raw events were swallowed.
            Event::ToolUse { tool_use: call } => {
                last.push_call(message::Block::ToolUse { call })
            }
            Event::ServerToolUse { tool_use: call } => {
                last.push_call(message::Block::ServerToolUse { call })
            }
            Event::McpToolUse {
                tool_use: call,
                server_name,
            } => {
                last.push_call(message::Block::McpToolUse { call, server_name })
            }
            // Applied or ignored above, before the turn was looked up.
            Event::MessageStart { .. }
            | Event::Ping
            | Event::MessageStop
            | Event::MessageDelta { .. }
            | Event::Other(_)
            | Event::JsonObject { .. } => {}
        }

        Ok(())
    }

    /// Extend a prompt with an [`ExtendOntoPrompt`]: a [`Message`], a
    /// [`stream::Event`], or a whole stream of them, applied as
    /// [`handle_stream_event`](Self::handle_stream_event) does.
    ///
    /// # Errors
    /// - If the turn order is incorrect.
    /// - If the stream fails, or an event cannot be applied to the prompt.
    ///   What came before stays, so the prompt can end in part of a turn.
    // Pre-existing, surfaced by clippy 1.98's `result_large_err`: the 136-byte
    // `ExtendError::Stream(stream::Error)` dwarfs the 8-byte `Ok`. The real fix
    // is to box that variant, which is what the sibling `ApplyEvent` variant
    // already does and documents — but it changes a public enum's shape, so it
    // does not belong in an unrelated batch change. Allowed here to keep the
    // gate honest about what this commit touched.
    #[allow(clippy::result_large_err)]
    pub async fn extend<E>(
        &mut self,
        extendable: E,
    ) -> Result<&mut Self, ExtendError>
    where
        E: ExtendOntoPrompt,
    {
        extendable.extend_onto(self).await
    }

    /// [`extend`](Self::extend) with a pinned stream.
    ///
    /// # Errors
    /// As for [`extend`](Self::extend).
    // Pre-existing, surfaced by clippy 1.98's `result_large_err`: the 136-byte
    // `ExtendError::Stream(stream::Error)` dwarfs the 8-byte `Ok`. The real fix
    // is to box that variant, which is what the sibling `ApplyEvent` variant
    // already does and documents — but it changes a public enum's shape, so it
    // does not belong in an unrelated batch change. Allowed here to keep the
    // gate honest about what this commit touched.
    #[allow(clippy::result_large_err)]
    pub async fn extend_stream<T>(
        &mut self,
        mut stream: std::pin::Pin<Box<T>>,
    ) -> Result<&mut Self, ExtendError>
    where
        T: futures::stream::Stream<Item = Result<stream::Event, stream::Error>>
            + Sized
            + Send,
    {
        loop {
            match stream.try_next().await? {
                Some(event) => self.handle_stream_event(event)?,
                None => break Ok(self),
            }
        }
    }

    /// Whether any block, in the system prompt or the messages, holds something
    /// this crate kept without understanding: see [`Block::has_unknown`] for
    /// what counts. A seated response keeps only its blocks, so its
    /// [`Message::has_unknown`] can say more.
    ///
    /// [`Block::has_unknown`]: message::Block::has_unknown
    /// [`Message::has_unknown`]: crate::response::Message::has_unknown
    pub fn has_unknown(&self) -> bool {
        let messages = self.messages.iter().map(|message| &message.content);
        self.system
            .iter()
            .chain(messages)
            .any(message::Content::has_unknown)
    }

    /// Initialize a [`Tool`](crate::tool::Tool) with this [`Prompt`] asynchronously.
    /// This will call [`Tool::on_init`](crate::tool::Tool::on_init) to set up the tool's initial context.
    pub async fn init_tool<T>(
        mut self,
        tool: &mut T,
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>>
    where
        T: ?Sized + crate::tool::Tool,
    {
        tool.on_init(&mut self).await?;
        Ok(self)
    }

    /// Update turn context for a tool.
    /// Call this before each conversation turn to refresh dynamic content.
    pub async fn update_tool_context<T>(
        &mut self,
        tool: &mut T,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>
    where
        T: ?Sized + crate::tool::Tool,
    {
        tool.on_turn(self).await
    }

    /// Tear down a [`Tool`](crate::tool::Tool), releasing resources it acquired in
    /// [`Tool::on_init`](crate::tool::Tool::on_init). Call this when the conversation ends; it invokes
    /// [`Tool::on_teardown`](crate::tool::Tool::on_teardown).
    pub async fn teardown_tool<T>(
        &mut self,
        tool: &mut T,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>
    where
        T: ?Sized + crate::tool::Tool,
    {
        tool.on_teardown(self).await
    }
}

/// Error when [`extend`]ing a [`Prompt`].
///
/// [`extend`]: Prompt::extend
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
#[non_exhaustive]
pub enum ExtendError {
    /// Turn Order is incorrect.
    TurnOrder(#[from] TurnOrderError),
    /// Error when applying a stream event to a prompt. Boxed to keep the
    /// error enum small ([`ApplyEventError`] carries a whole event).
    ApplyEvent(Box<ApplyEventError>),
    /// Stream error.
    Stream(#[from] stream::Error),
    /// Other error.
    Other(Box<dyn std::error::Error + Send + Sync>),
}

impl From<ApplyEventError> for ExtendError {
    fn from(error: ApplyEventError) -> Self {
        Self::ApplyEvent(Box::new(error))
    }
}

/// Object that can be appended to a [`Prompt`].
#[async_trait::async_trait]
pub trait ExtendOntoPrompt {
    /// Extend the prompt with the extendable object.
    async fn extend_onto(
        self,
        prompt: &mut Prompt,
    ) -> Result<&mut Prompt, ExtendError>;
}

#[async_trait::async_trait]
impl ExtendOntoPrompt for Message {
    async fn extend_onto(
        self,
        prompt: &mut Prompt,
    ) -> Result<&mut Prompt, ExtendError> {
        prompt.push_message(self).map_err(ExtendError::TurnOrder)?;
        Ok(prompt)
    }
}

#[async_trait::async_trait]
impl ExtendOntoPrompt for stream::Event {
    async fn extend_onto(
        self,
        prompt: &mut Prompt,
    ) -> Result<&mut Prompt, ExtendError> {
        prompt.handle_stream_event(self)?;
        Ok(prompt)
    }
}

#[async_trait::async_trait]
impl<T> ExtendOntoPrompt for T
where
    T: futures::stream::Stream<Item = Result<stream::Event, stream::Error>>
        + Sized
        + Send,
{
    async fn extend_onto(
        self,
        prompt: &mut Prompt,
    ) -> Result<&mut Prompt, ExtendError> {
        prompt.extend_stream(Box::pin(self)).await
    }
}

/// Reason for the error when applying a [`stream::Event`] to a [`Prompt`]. Its
/// text and `Debug` don't show the event.
#[derive(thiserror::Error, derive_more::IsVariant)]
#[non_exhaustive]
pub enum ApplyEventError {
    /// Turn Order is incorrect.
    #[error(transparent)]
    TurnOrderError {
        /// The cause of the error.
        #[from]
        error: TurnOrderError,
    },
    /// Expected the last message to be an [`Assistant`](message::Role::Assistant). Similar to
    /// TurnOrderError but more specific and does not originate from
    /// `push_message` or `add_message`.
    #[error(
        "`Role::Assistant` must be the final message role in the prompt to apply this `Event`."
    )]
    ExpectedAssistant {
        /// The [`Event`](stream::Event) that caused the error.
        event: stream::Event,
        /// The role of the last message.
        last: message::Role,
    },
    /// Delta application error.
    #[error(transparent)]
    Delta(#[from] DeltaError),
    /// Unexpected index. Not necessarily out of bounds, but applying this event
    /// would be incorrect.
    #[error("Index {actual} is unexpected: it can only be {max}.")]
    UnexpectedIndex {
        /// The [`Event`](stream::Event) that caused the error.
        event: stream::Event,
        /// The index the event has.
        actual: usize,
        /// The one index it could have: the next block's for a start, the last
        /// block's for a delta or a stop.
        max: usize,
    },
    /// Event cannot be applied to an empty prompt.
    #[error("The prompt is empty and cannot accept this `Event`.")]
    EmptyPrompt {
        /// The [`Event`](stream::Event) that caused the error.
        event: stream::Event,
    },
    /// This response continues a [resumed](Prompt::resume) turn, whose
    /// earlier blocks the prompt already ends with. See
    /// [`Prompt::handle_stream_event`].
    #[error(
        "A resumed turn cannot be streamed onto the prompt: assemble the \
         response, then `resume` from it or `seat` it."
    )]
    ResumedTurn {
        /// The [`MessageStart`](stream::Event::MessageStart).
        event: stream::Event,
    },
    /// JSON in the event is nested so deep that the prompt could be saved, but
    /// not loaded again: see [`TurnOrderError::TooDeep`].
    #[error(
        "The `Event` holds JSON nested {depth} deep: with more than {} the \
         prompt could be saved, but not loaded again.",
        crate::utils::MAX_DEPTH
    )]
    TooDeep {
        /// The [`Event`](stream::Event) that caused the error.
        event: stream::Event,
        /// How deep the turn's JSON would be nested with it.
        depth: usize,
    },
    /// The turn has no content block for this delta or block stop to apply
    /// to (it came before any `content_block_start`).
    #[error("The last message has no content block for this `Event`.")]
    NoBlock {
        /// The [`Event`](stream::Event) that caused the error.
        event: stream::Event,
    },
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for Prompt {
    /// Format the [`Prompt`] as markdown in OpenAI style: "System", "User" and
    /// "Assistant" headings, and "Tool" for a user message of tool results.
    /// They are H3 unless
    /// [`heading_level`](crate::markdown::Options::heading_level) is set.
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        use pulldown_cmark::{Event, HeadingLevel::H3, Tag, TagEnd};

        // TODO: Add the title if there is metadata for it. Also add a metadata
        // option to Options to include arbitrary metadata. In my use case I am
        // feeding the markdown to another model that will make use of this data
        // so it does need to be included.

        let system: Box<dyn Iterator<Item = Event<'_>>> = if let Some(system) =
            self.system
                .as_ref()
                .map(|s| s.markdown_events_custom(options))
        {
            if options.system {
                let heading_level = options.heading_level.unwrap_or(H3);

                let header = [
                    Event::Start(Tag::Heading {
                        level: heading_level,
                        id: None,
                        classes: vec![],
                        attrs: if options.attrs {
                            vec![("role".into(), Some("system".into()))]
                        } else {
                            vec![]
                        },
                    }),
                    Event::Text("System".into()),
                    Event::End(TagEnd::Heading(heading_level)),
                ];

                Box::new(header.into_iter().chain(system))
            } else {
                Box::new(std::iter::empty())
            }
        } else {
            Box::new(std::iter::empty())
        };

        // The tool definitions, after the system prompt, when asked for:
        // each as its name and its definition's JSON (a custom tool's as its
        // own renderer gives it, without wire-only fields)
        let tools: Box<dyn Iterator<Item = Event<'_>>> = match &self.tools {
            Some(defs) if options.tools && !defs.is_empty() => {
                let heading_level = options.heading_level.unwrap_or(H3);
                let header = [
                    Event::Start(Tag::Heading {
                        level: heading_level,
                        id: None,
                        classes: vec![],
                        attrs: vec![],
                    }),
                    Event::Text("Tools".into()),
                    Event::End(TagEnd::Heading(heading_level)),
                ];
                let defs = defs.iter().flat_map(move |def| {
                    let name = [
                        Event::Start(Tag::Paragraph),
                        Event::Code(def.name().to_owned().into()),
                        Event::End(TagEnd::Paragraph),
                    ];
                    // Each definition whole, `strict` included: a reader of
                    // a transcript must see what changes decoding
                    let body: Box<dyn Iterator<Item = Event<'_>>> = match def {
                        tool::MethodDef::Custom(custom) => Box::new(
                            [
                                Event::Start(Tag::CodeBlock(
                                    pulldown_cmark::CodeBlockKind::Fenced(
                                        "json".into(),
                                    ),
                                )),
                                Event::Text(
                                    crate::markdown::json(custom, true).into(),
                                ),
                                Event::End(TagEnd::CodeBlock),
                            ]
                            .into_iter(),
                        ),
                        tool::MethodDef::Server(server) => Box::new(
                            [
                                Event::Start(Tag::CodeBlock(
                                    pulldown_cmark::CodeBlockKind::Fenced(
                                        "json".into(),
                                    ),
                                )),
                                Event::Text(
                                    crate::markdown::json(server, true).into(),
                                ),
                                Event::End(TagEnd::CodeBlock),
                            ]
                            .into_iter(),
                        ),
                    };
                    name.into_iter().chain(body)
                });
                Box::new(header.into_iter().chain(defs))
            }
            _ => Box::new(std::iter::empty()),
        };

        let messages = self
            .messages
            .iter()
            .flat_map(move |m| m.markdown_events_custom(options));

        // The settings: the request less what is rendered elsewhere, and the
        // tokens somebody could spend
        let settings: Box<dyn Iterator<Item = Event<'_>>> = if options.settings
        {
            let mut rest = serde_json::to_value(self).unwrap_or_else(|error| {
                format!("(can't be shown as JSON: {error})").into()
            });
            if let Some(map) = rest.as_object_mut() {
                map.retain(|key, _| {
                    !matches!(
                        key.as_str(),
                        "system"
                            | "tools"
                            | "messages"
                            | "fallback_credit_token"
                    )
                });
                if let Some(resumption) =
                    map.get_mut("resumption").and_then(|r| r.as_object_mut())
                {
                    resumption.retain(|key, _| key != "token");
                }
            }
            let heading_level = options.heading_level.unwrap_or(H3);
            Box::new(
                [
                    Event::Start(Tag::Heading {
                        level: heading_level,
                        id: None,
                        classes: vec![],
                        attrs: vec![],
                    }),
                    Event::Text("Settings".into()),
                    Event::End(TagEnd::Heading(heading_level)),
                    Event::Start(Tag::CodeBlock(
                        pulldown_cmark::CodeBlockKind::Fenced("json".into()),
                    )),
                    Event::Text(
                        crate::utils::redact(&crate::markdown::json(
                            &rest, true,
                        ))
                        .into(),
                    ),
                    Event::End(TagEnd::CodeBlock),
                ]
                .into_iter(),
            )
        } else {
            Box::new(std::iter::empty())
        };

        Box::new(system.chain(settings).chain(tools).chain(messages))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::num::NonZeroU16;

    use crate::{Id, prompt::message::Role};

    const STOP_SEQUENCES: [&str; 2] = ["stop1", "stop2"];

    #[test]
    fn defer_tools_marks_only_custom_tools() {
        let prompt = Prompt::default()
            .add_tool(crate::tool::CustomMethodDef::simple("a", "Tool A."))
            .add_tool(crate::tool::CustomMethodDef::simple("b", "Tool B."))
            .add_tool(crate::tool::ServerMethodDef::tool_search_regex())
            .defer_tools();

        let methods = prompt.tools.as_ref().unwrap();
        // Both custom tools are now deferred...
        for def in methods.iter().filter_map(|d| d.as_method()) {
            assert_eq!(def.defer_loading, Some(true));
        }
        // ...and the server tool-search tool is untouched (never deferred),
        // satisfying the API's "at least one non-deferred tool" rule.
        let json = serde_json::to_value(&prompt).unwrap();
        let tools = json["tools"].as_array().unwrap();
        let search = tools
            .iter()
            .find(|t| t["type"] == "tool_search_tool_regex_20251119")
            .unwrap();
        assert!(search.get("defer_loading").is_none());
    }

    #[test]
    fn add_tools_appends_each_method() {
        use crate::tool::CustomMethodDef;
        // Appends to any tools already present rather than replacing them.
        let prompt = Prompt::default()
            .add_tool(CustomMethodDef::simple("a", "Tool A."))
            .add_tools([
                CustomMethodDef::simple("b", "Tool B."),
                CustomMethodDef::simple("c", "Tool C."),
            ]);

        let names: Vec<_> = prompt
            .tools
            .as_ref()
            .unwrap()
            .iter()
            .filter_map(|d| d.as_method())
            .map(|m| m.name.as_ref())
            .collect();
        assert_eq!(names, ["a", "b", "c"]);
    }

    #[test]
    fn register_tool_pulls_definitions() {
        use crate::tool::{CustomMethodDef, MethodDef, Tool, Use};

        struct PairTool;

        #[async_trait::async_trait]
        impl Tool for PairTool {
            fn name(&self) -> &str {
                "PairTool"
            }
            fn definitions(&self) -> Vec<MethodDef> {
                vec![
                    CustomMethodDef::simple("PairTool__a", "A.").into(),
                    CustomMethodDef::simple("PairTool__b", "B.").into(),
                ]
            }
            async fn call(&mut self, call: Use) -> crate::tool::Result {
                crate::tool::Result::new(call.id, "ok")
            }
        }

        // A short-lived `Prompt` accepts the tool's `MethodDef`s.
        let prompt = Prompt::default().register_tool(&PairTool);
        let names: Vec<_> = prompt
            .tools
            .as_ref()
            .unwrap()
            .iter()
            .filter_map(|d| d.as_method())
            .map(|m| m.name.as_ref())
            .collect();
        assert_eq!(names, ["PairTool__a", "PairTool__b"]);
    }

    #[test]
    fn debug_hides_messages_shows_config() {
        let prompt = Prompt {
            top_p: Some(0.9),
            container: Some("container-xyz".into()),
            service_tier: Some(ServiceTier::Auto),
            inference_geo: Some(InferenceGeo::Us),
            ..Default::default()
        }
        .add_message((Role::User, "SECRET-USER-DATA"))
        .unwrap();

        let dbg = format!("{prompt:?}");
        // The chat history is the privacy-sensitive part: content hidden, only
        // the count shown.
        assert!(!dbg.contains("SECRET-USER-DATA"), "messages leaked: {dbg}");
        assert!(dbg.contains("messages: <1 hidden>"), "{dbg}");
        // Request configuration is shown in full — these fields were all
        // missing from the Debug impl before #73.
        assert!(dbg.contains("container-xyz"), "container hidden: {dbg}");
        assert!(dbg.contains("top_p: Some(0.9)"), "top_p hidden: {dbg}");
        assert!(dbg.contains("service_tier"), "service_tier hidden: {dbg}");
        assert!(dbg.contains("inference_geo"), "inference_geo hidden: {dbg}");
    }

    /// Outside the crate, `Prompt` can't be written as a struct expression. No
    /// `..` below, so a new field doesn't compile until it is here, and then
    /// fails until a builder method sets it.
    #[test]
    fn every_field_has_a_builder() {
        let Prompt {
            model,
            messages,
            max_tokens,
            metadata,
            stop_sequences,
            stream,
            system,
            temperature,
            tool_choice,
            tools,
            mcp_servers,
            top_k,
            top_p,
            thinking,
            output_config,
            service_tier,
            inference_geo,
            billing_policy,
            container,
            speed,
            diagnostics,
            cache_control,
            fallbacks,
            fallback_credit_token,
            resumption,
            server_timeout_minutes,
            context_management,
            compaction,
            thread,
        } = Prompt::default()
            .model(Id::Opus56)
            .messages([(Role::User, "Hello")])
            .unwrap()
            .max_tokens(1)
            .metadata([("user_id", "1")])
            .unwrap()
            .stop_sequences(["stop"])
            .stream()
            .system("Be brief.")
            .temperature(0.5)
            .tool_choice(tool::Choice::default())
            .tools([CustomMethodDef::simple("f", "F.")])
            .mcp_servers([tool::McpServer::new("w", "https://example.com")])
            .top_k(NonZeroU16::MIN)
            .top_p(0.5)
            .thinking(Thinking::adaptive())
            .output_config(Effort::Low)
            .service_tier(ServiceTier::Auto)
            .inference_geo(InferenceGeo::Us)
            .billing_policy(BillTo::UserProfile)
            .container("container_1")
            .speed(Speed::Fast)
            .diagnostics(Diagnostics::default())
            .auto_cache()
            .unwrap()
            .fallbacks([Id::Opus5])
            .fallback_credit_token("token")
            .resumption(Resumption::enabled())
            .server_timeout_minutes(15)
            .context_management(ClearToolUses::default())
            .compaction(Compaction::default())
            .thread(Thread::Create);

        assert_eq!(model, Id::Opus56);
        assert_eq!(messages.len(), 1);
        assert_eq!(max_tokens, 1);
        assert_eq!(metadata.len(), 1);
        let set = [
            ("stop_sequences", stop_sequences.is_some()),
            ("stream", stream.is_some()),
            ("system", system.is_some()),
            ("temperature", temperature.is_some()),
            ("tool_choice", tool_choice.is_some()),
            ("tools", tools.is_some()),
            ("mcp_servers", mcp_servers.is_some()),
            ("top_k", top_k.is_some()),
            ("top_p", top_p.is_some()),
            ("thinking", thinking.is_some()),
            ("output_config", output_config.is_some()),
            ("service_tier", service_tier.is_some()),
            ("inference_geo", inference_geo.is_some()),
            ("billing_policy", billing_policy.is_some()),
            ("container", container.is_some()),
            ("speed", speed.is_some()),
            ("diagnostics", diagnostics.is_some()),
            ("cache_control", cache_control.is_some()),
            ("fallbacks", fallbacks.is_some()),
            ("fallback_credit_token", fallback_credit_token.is_some()),
            ("resumption", resumption.is_some()),
            ("server_timeout_minutes", server_timeout_minutes.is_some()),
            ("context_management", context_management.is_some()),
            ("compaction", compaction.is_some()),
            ("thread", thread.is_some()),
        ];
        for (field, set) in set {
            assert!(set, "no builder method set {field}");
        }
    }

    // Credit to GitHub Copilot for the following tests.

    #[test]
    fn test_default_request() {
        let request = Prompt::default();
        assert_eq!(request.model, crate::model::Model::default());
        assert!(request.messages.is_empty());
        assert_eq!(request.max_tokens, 4096);
        assert!(request.metadata.is_empty());
        assert!(request.stop_sequences.is_none());
        assert!(request.stream.is_none());
        assert!(request.system.is_none());
        assert!(request.temperature.is_none());
        assert!(request.tool_choice.is_none());
        assert!(request.tools.is_none());
        assert!(request.top_k.is_none());
        assert!(request.top_p.is_none());
    }

    #[test]
    fn test_stream_on() {
        let request = Prompt::default().stream();
        assert_eq!(request.stream, Some(true));
    }

    #[test]
    fn test_stream_off() {
        let request = Prompt::default().no_stream();
        assert_eq!(request.stream, Some(false));
    }

    #[test]
    fn test_prompt_debug_hides_messages() {
        let request = Prompt::default().add_message((Role::User, "Hello"));
        let debug = format!("{:?}", request);
        assert!(!debug.contains("Hello"));
    }

    #[test]
    fn test_set_model() {
        let model = Id::default();
        let request = Prompt::default().model(model); // Id is Copy
        assert_eq!(request.model, crate::model::Model::default());
    }

    fn create_test_messages() -> [Message; 2] {
        let message = Message::new(Role::User, Content::text("Hello"));

        let message2 = Message::new(Role::Assistant, Content::text("Hi"));

        [message, message2]
    }

    #[test]
    fn test_messages() {
        let request =
            Prompt::default().messages(create_test_messages()).unwrap();
        assert_eq!(request.messages, create_test_messages());
    }

    #[test]
    fn test_add_message() {
        let prompt = Prompt::default()
            .add_message((Role::User, "Hello"))
            .unwrap()
            .add_message((Role::Assistant, "Hi"))
            .unwrap();
        assert_eq!(prompt.messages.len(), 2);
        assert_eq!(prompt.messages[0], (Role::User, "Hello").into());
        assert_eq!(prompt.messages[1], (Role::Assistant, "Hi").into());
    }

    #[test]
    #[should_panic]
    fn test_add_message_turn_order() {
        let prompt = Prompt::default()
            .add_message((Role::User, "Hello"))
            .unwrap();
        prompt.add_message((Role::User, "Hi")).unwrap();
    }

    #[test]
    #[should_panic]
    fn test_add_messages_turn_order() {
        Prompt::default()
            .add_messages([(Role::User, "Hello"), (Role::User, "And boom!")])
            .unwrap();
    }

    #[test]
    fn test_push_message() {
        let mut prompt = Prompt::default();
        prompt.push_message((Role::User, "Hello")).unwrap();
        prompt.push_message((Role::Assistant, "Hi")).unwrap();
        assert_eq!(prompt.messages.len(), 2);
    }

    #[test]
    #[should_panic]
    fn test_push_message_turn_order() {
        let mut prompt = Prompt::default();
        prompt.push_message((Role::User, "Hello")).unwrap();
        prompt.push_message((Role::User, "Hi")).unwrap();
    }

    #[test]
    fn test_push_messages() {
        let mut prompt = Prompt::default();
        prompt
            .push_messages([(Role::User, "Hello"), (Role::Assistant, "Hi")])
            .unwrap();
        assert_eq!(prompt.messages.len(), 2);
    }

    #[test]
    fn test_push_messages_turn_order() {
        let mut prompt = Prompt::default();
        let result =
            prompt.push_messages([(Role::User, "Hello"), (Role::User, "Hi")]);
        assert!(result.is_err());
        assert!(prompt.messages.is_empty());
    }

    #[test]
    fn test_system_cannot_be_first() {
        let err = Prompt::default()
            .add_message((Role::System, "be terse"))
            .unwrap_err();
        assert!(matches!(err, TurnOrderError::BadFirst { .. }));
    }

    #[test]
    fn test_system_follows_user_and_ends_array() {
        // user → system, with system as the last entry, is legal.
        let prompt = Prompt::default()
            .add_message((Role::User, "hi"))
            .unwrap()
            .add_message((Role::System, "be terse"))
            .unwrap();
        assert_eq!(prompt.messages.len(), 2);
        prompt.check_turn_order().unwrap();
    }

    #[test]
    fn test_system_between_user_and_assistant() {
        // user → system → assistant is legal.
        let prompt = Prompt::default()
            .add_messages([
                (Role::User, "hi"),
                (Role::System, "be terse"),
                (Role::Assistant, "ok."),
            ])
            .unwrap();
        prompt.check_turn_order().unwrap();
    }

    #[test]
    fn test_system_cannot_follow_assistant() {
        // assistant → system is rejected unless the assistant turn ends in a
        // server-tool result (see test_system_after_server_tool_tails).
        let err = Prompt::default()
            .add_message((Role::User, "hi"))
            .unwrap()
            .add_message((Role::Assistant, "hello!"))
            .unwrap()
            .add_message((Role::System, "be terse"))
            .unwrap_err();
        assert!(matches!(err, TurnOrderError::BadTransition { .. }));
    }

    /// An MCP call is in flight, answered and resumed as a server tool's is.
    /// Each rule verified live (2026-12-23), on these captured blocks.
    #[test]
    fn test_mcp_turn_order() {
        use crate::prompt::message::{Block, Content};

        let call: Block = serde_json::from_str(include_str!(
            "../test/data/server_tools/mcp_tool_use.json"
        ))
        .unwrap();
        let result: Block = serde_json::from_str(include_str!(
            "../test/data/server_tools/mcp_tool_result.json"
        ))
        .unwrap();
        let turn = |blocks: &[&Block]| {
            Message::from((
                Role::Assistant,
                Content(blocks.iter().map(|b| (*b).clone()).collect()),
            ))
        };
        let user = Message::from((Role::User, "Hi."));
        let system = Message::from((Role::System, "Be terse."));

        let paused = turn(&[&call]);
        assert_eq!(paused.tool_uses().count(), 0, "not ours to run");
        assert!(paused.tool_use().is_none());
        assert_eq!(paused.unfinished_server_tool_uses().count(), 1);
        for next in [&user, &system] {
            assert!(paused.may_precede(next).is_err());
        }
        paused.may_precede(&turn(&[&result])).unwrap();

        let done = turn(&[&call, &result]);
        assert_eq!(done.unfinished_server_tool_uses().count(), 0);
        for next in [&user, &system] {
            done.may_precede(next).unwrap();
        }
    }

    /// Offline mirror of the live `count_tokens` placement probes
    /// (`client::tests::test_count_tokens_validates_system_placement`):
    /// assistant → system is legal iff the assistant turn ends in a
    /// server-tool *result* — strictly the last block, and a *use* (the
    /// paused-turn tail) does not qualify. The fixture blocks keep the
    /// shapes wire-sourced, and the result answers the use (a use no result
    /// answers is in flight — see `test_unfinished_server_tool_use`).
    #[test]
    fn test_system_after_server_tool_tails() {
        use crate::prompt::message::{Block, Content};

        let search_use: Block = serde_json::from_str(include_str!(
            "../test/data/server_tools/server_tool_use.json"
        ))
        .unwrap();
        let search_result: Block = serde_json::from_str(include_str!(
            "../test/data/server_tools/web_search_result.json"
        ))
        .unwrap();
        let text = Block::text("done.");

        // (assistant tail blocks, may a system turn follow?)
        let cases = [
            (vec![text.clone(), search_use.clone()], false), // paused turn
            (
                vec![search_use.clone(), search_result.clone(), text.clone()],
                false, // "ending in" is strict on the last block
            ),
            (vec![search_use, search_result], true),
        ];

        for (blocks, legal) in cases {
            let outcome = Prompt::default()
                .add_message((Role::User, "fetch it"))
                .unwrap()
                .add_message((Role::Assistant, Content(blocks)))
                .unwrap()
                .add_message((Role::System, "note"));
            assert_eq!(outcome.is_ok(), legal);
        }
    }

    /// A search and a client call at once (captured, 2026-12-23): the search
    /// waits. Each case is as the API answers it on `count_tokens`.
    #[test]
    fn test_waiting_server_tool_use() {
        use crate::prompt::message::{Block, Content};

        let turn = |json: &str| -> Message {
            let response: crate::response::Message =
                crate::utils::roundtrip(json);
            response.inner.into()
        };
        let mixed =
            turn(include_str!("../test/data/waiting/mixed.response.json"));
        let answered =
            turn(include_str!("../test/data/waiting/answered.response.json"));
        let id = mixed.tool_uses().next().unwrap().id.clone();
        let search = mixed.unfinished_server_tool_uses().next().unwrap();
        let result = || Block::from(tool::Result::new(id.clone(), "12:00"));
        let user = |blocks: Vec<Block>| -> Message {
            (Role::User, Content(blocks)).into()
        };
        let system = || Message::from((Role::System, "Be terse."));
        let text = || Block::text("Thanks.");
        let say = |text: &str| Message::from((Role::Assistant, text));

        let refusal: crate::stream::ErrorEvent = serde_json::from_str(
            include_str!("../test/data/waiting/text_after.error.json"),
        )
        .unwrap();
        assert!(refusal.error.message().contains(search));

        for (case, turns, legal) in [
            ("results", vec![user(vec![result()])], true),
            ("text too", vec![user(vec![result(), text()])], false),
            ("no results", vec![user(vec![text()])], false),
            ("a note", vec![user(vec![result()]), system()], true),
            (
                "its result",
                vec![user(vec![result()]), answered.clone()],
                true,
            ),
            (
                "then the user",
                vec![
                    user(vec![result()]),
                    system(),
                    answered.clone(),
                    user(vec![text()]),
                ],
                true,
            ),
            (
                "no result of its own",
                vec![user(vec![result()]), say("It is noon.")],
                false,
            ),
        ] {
            let base =
                || Prompt::user("Go.").add_message(mixed.clone()).unwrap();
            let mut whole = base();
            whole.messages.extend(turns.clone());
            assert_eq!(whole.check_turn_order().is_ok(), legal, "{case}");
            let pushed = turns
                .iter()
                .cloned()
                .try_fold(base(), |prompt, turn| prompt.add_message(turn));
            assert_eq!(pushed.is_ok(), legal, "push: {case}");
            let mut seated = base();
            let outcome = turns
                .into_iter()
                .try_for_each(|turn| seated.seat(turn).map(drop));
            assert_eq!(outcome.is_ok(), legal, "seat: {case}");
        }

        // `seat` would merge the text in behind the result.
        let mut prompt = Prompt::user("Go.")
            .add_message(mixed.clone())
            .unwrap()
            .add_message(user(vec![result()]))
            .unwrap();
        assert_eq!(prompt.unfinished_server_tool_uses(), [search]);
        let before = prompt.clone();
        let error = prompt.seat(user(vec![text()])).unwrap_err();
        assert!(matches!(
            error,
            TurnOrderError::UnfinishedServerToolUse { unfinished, .. }
                if unfinished == [search]
        ));
        assert_eq!(prompt, before);
        prompt.seat(answered).unwrap();
        assert!(prompt.unfinished_server_tool_uses().is_empty());
        prompt.seat(user(vec![text()])).unwrap();
    }

    /// Offline mirror of the live "abandoning a paused server tool" probe
    /// (`client::tests::test_count_tokens_validates_system_placement`): a
    /// `server_tool_use` no result answers admits only its continuation. A
    /// programmatic call awaiting client results is not in flight.
    #[test]
    fn test_unfinished_server_tool_use() {
        use crate::prompt::message::{Block, Content};

        let block =
            |json: &str| -> Block { serde_json::from_str(json).unwrap() };
        let search_use = block(include_str!(
            "../test/data/server_tools/server_tool_use.json"
        ));
        let search_result = block(include_str!(
            "../test/data/server_tools/web_search_result.json"
        ));
        let text = Block::text("searching…");
        // Programmatic tool calling, as captured: a code-execution
        // `server_tool_use` whose client call (`caller.tool_id`) awaits a
        // `tool_result`.
        let ptc = crate::stream::tests::assembled(include_str!(
            "../test/data/server_tools/ptc.sse.stream.jsonl"
        ));
        let ptc_turn: Vec<Block> = ptc.inner.content.iter().cloned().collect();
        let ptc_call = ptc.inner.content.tool_uses().next().unwrap();
        let ptc_answer = Block::from(crate::tool::Result::new(
            ptc_call.id.clone(),
            "{\"revenue\": 1}",
        ));

        let with = |assistant: Vec<Block>, next: Message| {
            let mut prompt = Prompt::user("search it");
            prompt
                .messages
                .push((Role::Assistant, Content(assistant)).into());
            prompt.messages.push(next);
            prompt.check_turn_order()
        };
        let paused = vec![text.clone(), search_use.clone()];
        let unfinished = |outcome: Result<(), TurnOrderError>| {
            matches!(
                outcome,
                Err(TurnOrderError::UnfinishedServerToolUse { unfinished, .. })
                    if unfinished == ["srvtoolu_01XAxdGfRL2vypN6SF17MJXT"]
            )
        };

        // Paused: a user turn abandons it in place (the live 400).
        assert!(unfinished(with(paused.clone(), (Role::User, "nvm").into())));
        // Its continuation is the one legal successor.
        with(
            paused,
            (Role::Assistant, Content(vec![search_result.clone()])).into(),
        )
        .unwrap();
        // Answered in the same turn (a merged continuation): anything goes.
        with(
            vec![search_use.clone(), search_result.clone()],
            (Role::User, "thanks").into(),
        )
        .unwrap();
        // Ending in *a* result doesn't excuse an earlier unanswered use.
        let other_result = block(include_str!(
            "../test/data/server_tools/web_fetch_result.json"
        ));
        assert!(unfinished(with(
            vec![search_use, other_result],
            (Role::System, "note").into(),
        )));
        // PTC: the container waits on the client, which answers next.
        let container = |b: &Block| matches!(b, Block::ServerToolUse { .. });
        assert!(ptc_turn.iter().any(container));
        with(ptc_turn, (Role::User, Content(vec![ptc_answer])).into()).unwrap();
    }

    #[test]
    fn test_system_must_be_followed_by_assistant() {
        // system → user is rejected: a system turn must end the array or be
        // immediately followed by an assistant turn.
        let err = Prompt::default()
            .add_messages([
                (Role::User, "hi"),
                (Role::System, "be terse"),
                (Role::User, "still there?"),
            ])
            .unwrap_err();
        assert!(matches!(err, TurnOrderError::BadTransition { .. }));
    }

    /// The `count_tokens` probes of 2026-12-23 (Haiku 5.5): which turns the
    /// API takes, one [`placement_turn`] letter each.
    const SYSTEM_PLACEMENTS: [(&str, bool); 15] = [
        ("EU", true),
        ("UE", true),
        ("UAE", true),
        ("UEAU", true),
        ("UAEEU", true),
        ("USE", true),
        ("UES", true),
        ("USSAU", true),
        ("UTER", true),
        ("UTRES", true),
        ("SU", false),
        ("USU", false),
        ("USEU", false),
        ("UAES", false),
        ("UTSR", false),
    ];

    /// `U`ser, `A`ssistant, `S`ystem, a system message that only sets the
    /// `E`ffort, a client `T`ool call, or its `R`esult.
    fn placement_turn(letter: char) -> Message {
        match letter {
            'U' => (Role::User, "hi").into(),
            'A' => (Role::Assistant, "yo").into(),
            'S' => (Role::System, "note").into(),
            'E' => SystemMessage::effort(Effort::Low).into(),
            'T' => tool::Use::new("f", serde_json::json!({}))
                .with_id("t1")
                .into(),
            'R' => tool::Result::new("t1", "ok").into(),
            other => panic!("no turn {other}"),
        }
    }

    #[test]
    fn test_system_placement_matches_the_probes() {
        for (turns, legal) in SYSTEM_PLACEMENTS {
            let mut turns_ = turns.chars().map(placement_turn);
            let whole = Prompt::default().messages(turns_.clone());
            assert_eq!(whole.is_ok(), legal, "{turns}");
            let pushed =
                turns_.try_fold(Prompt::default(), Prompt::add_message);
            assert_eq!(pushed.is_ok(), legal, "{turns}, one at a time");
        }
    }

    /// Drift detector for [`SYSTEM_PLACEMENTS`].
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "requires a real API key (but free: count_tokens only)"]
    async fn test_count_tokens_agrees_on_system_placement() {
        let client = crate::Client::new(crate::utils::load_api_key().await)
            .unwrap()
            .beta(crate::Beta::MidConversationOutputConfig);
        for (turns, legal) in SYSTEM_PLACEMENTS {
            let prompt = Prompt {
                messages: turns.chars().map(placement_turn).collect(),
                ..Prompt::default().model(crate::Id::Haiku55).add_tool(
                    CustomMethodDef::builder("f")
                        .description("f")
                        .string_param("x", "x", true)
                        .build()
                        .unwrap(),
                )
            };
            let counted = client.count_tokens(&prompt).await;
            assert_eq!(counted.is_ok(), legal, "{turns}: {counted:?}");
        }
    }

    /// Every control of this kind in one conversation, on the wire.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_conversation_controls_live() {
        use crate::Beta;

        let client = crate::Client::new(crate::utils::load_api_key().await)
            .unwrap()
            .beta(Beta::MidConversationOutputConfig)
            .beta(Beta::MidConversationSystemClearAt)
            .beta(Beta::TaskBudgets)
            .beta(Beta::ThinkingBindingControls);
        let mut prompt = Prompt::user("Which is larger, 17*69 or 19*62?")
            .model(crate::Id::Haiku55)
            .task_budget(20_000)
            .thinking(
                Thinking::adaptive()
                    .display(ThinkingDisplay::Summarized)
                    .block_binding(PrefixMismatchBehavior::DropBlock),
            );
        let mut pending = vec![];
        let reminder = SystemMessage::from("Work it out step by step.")
            .clear_at(ClearAt::NextUserMessage);
        prompt.seat_with(reminder, &mut pending).unwrap();
        let response = client.message(&prompt).await.unwrap();
        assert_eq!(response.input_transformations.as_deref(), Some(&[][..]));

        let thoughts = response.inner.content.thoughts().count();
        prompt.seat_with(response, &mut pending).unwrap();
        prompt
            .seat_with(SystemMessage::effort(Effort::Low), &mut pending)
            .unwrap();
        prompt
            .seat_with((Role::User, "Say OK."), &mut pending)
            .unwrap();
        // The edit that breaks the thinking's prefix.
        let prompt = prompt.system("Be brief.");
        let response = client.message(&prompt).await.unwrap();
        let entries = response.input_transformations.unwrap();
        assert_eq!(entries.len(), thoughts);
        assert!(entries.iter().all(|entry| entry.is_dropped()));
    }

    /// The bodies the API took on 2026-12-23, built with the crate.
    #[test]
    fn system_message_extras_match_the_captured_requests() {
        let captured = |raw: &str| -> serde_json::Value {
            serde_json::from_str::<serde_json::Value>(raw).unwrap()["messages"]
                .take()
        };
        let clearing = Prompt::user("Name a color.")
            .add_message(
                SystemMessage::from("Answer in one word.")
                    .clear_at(ClearAt::NextUserMessage),
            )
            .unwrap()
            .add_message(
                SystemMessage::from("Use lowercase.").clear_at(ClearAt::Never),
            )
            .unwrap();
        let effort = Prompt::user("Name a color.")
            .add_message((Role::Assistant, "Blue."))
            .unwrap()
            .add_message(SystemMessage::effort(Effort::Low))
            .unwrap()
            .add_message((Role::User, "Another one."))
            .unwrap();
        for (prompt, raw) in [
            (
                clearing,
                include_str!("../test/data/requests/system_clear_at.json"),
            ),
            (
                effort,
                include_str!("../test/data/requests/system_effort.json"),
            ),
        ] {
            let received: Prompt = serde_json::from_str(raw).unwrap();
            assert_eq!(received.messages, prompt.messages);
            // A string `content` is sent back as one text block.
            let blocks = |mut messages: serde_json::Value| {
                for message in messages.as_array_mut().unwrap() {
                    let content = &mut message["content"];
                    if let Some(text) = content.as_str() {
                        *content =
                            serde_json::json!([{"type": "text", "text": text}]);
                    }
                }
                messages
            };
            assert_eq!(
                blocks(serde_json::to_value(&prompt.messages).unwrap()),
                blocks(captured(raw))
            );
        }
    }

    /// Notes that last differently, or set the effort, are never merged:
    /// buffered or seated, each keeps its own settings, in order.
    #[test]
    fn test_seat_keeps_unlike_notes_apart() {
        let scoped = |text: &str| {
            SystemMessage::from(text).clear_at(ClearAt::NextUserMessage)
        };
        let notes = || {
            [
                SystemMessage::from("a"),
                SystemMessage::from("b"),
                scoped("c"),
                scoped("d"),
                SystemMessage::effort(Effort::Low),
                SystemMessage::from("e"),
            ]
        };
        let expected: Vec<Message> = [
            ["a", "b"].into_iter().collect(),
            ["c", "d"]
                .into_iter()
                .collect::<SystemMessage>()
                .clear_at(ClearAt::NextUserMessage),
            SystemMessage::effort(Effort::Low),
            SystemMessage::from("e"),
        ]
        .map(Message::from)
        .into();

        // After a user turn they seat at once.
        let mut pending = vec![];
        let mut now = Prompt::user("hi");
        let seated = notes().map(|n| now.seat_with(n, &mut pending).unwrap());
        use Seated::*;
        assert_eq!(
            seated,
            [Appended, Merged, Appended, Merged, Appended, Appended]
        );
        assert_eq!(now.messages[1..], expected);

        // After an assistant turn they wait for the next user turn.
        let mut later = Prompt::user("hi")
            .add_message((Role::Assistant, "hello"))
            .unwrap();
        for note in notes() {
            assert_eq!(later.seat_with(note, &mut pending).unwrap(), Buffered);
        }
        assert_eq!(pending.len(), 4);
        later
            .seat_with((Role::User, "go on"), &mut pending)
            .unwrap();
        assert!(pending.is_empty());
        assert_eq!(later.messages[3..], expected);
        later
            .seat_with((Role::Assistant, "ok"), &mut pending)
            .unwrap();
        later.check_turn_order().unwrap();
    }

    #[test]
    fn test_user_matches_add_message() {
        let expected =
            Prompt::default().add_message((Role::User, "hi")).unwrap();

        assert_eq!(Prompt::user("hi"), expected);
        assert_eq!(Prompt::from("hi"), expected);
        assert!(Prompt::user("hi").check_turn_order().is_ok());
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "tool_result blocks must lead")]
    fn test_user_asserts_results_lead() {
        let content = Content(vec![
            message::Block::from("see:"),
            message::Block::from(crate::tool::Result::new("id", "out")),
        ]);
        let _ = Prompt::user(content);
    }

    #[test]
    fn test_seat_appends_then_merges_same_role() {
        let mut prompt = Prompt::default();
        let mut pending = vec![];

        assert_eq!(
            prompt.seat_with((Role::User, "hi"), &mut pending).unwrap(),
            Seated::Appended
        );
        assert_eq!(
            prompt
                .seat_with((Role::Assistant, "one."), &mut pending)
                .unwrap(),
            Seated::Appended
        );
        // A second assistant turn concatenates onto the tail.
        assert_eq!(
            prompt
                .seat_with((Role::Assistant, "two."), &mut pending)
                .unwrap(),
            Seated::Merged
        );
        assert_eq!(prompt.messages.len(), 2);
        assert_eq!(prompt.messages[1].content.len(), 2);
        assert!(pending.is_empty());
    }

    #[test]
    fn test_seat_buffers_system_when_tail_forbids() {
        // Tail is an assistant turn → a system turn may not follow, so the note
        // buffers instead of erroring.
        let mut prompt = Prompt::default();
        let mut pending = vec![];
        prompt.seat_with((Role::User, "hi"), &mut pending).unwrap();
        prompt
            .seat_with((Role::Assistant, "hello"), &mut pending)
            .unwrap();

        assert_eq!(
            prompt
                .seat_with((Role::System, "be terse"), &mut pending)
                .unwrap(),
            Seated::Buffered
        );
        assert_eq!(prompt.messages.len(), 2);
        assert!(!pending.is_empty());
    }

    #[test]
    fn test_seat_eager_seats_system_after_user() {
        // Tail is a user turn → the note seats immediately, ending the array.
        let mut prompt = Prompt::default();
        let mut pending = vec![];
        prompt.seat_with((Role::User, "hi"), &mut pending).unwrap();

        assert_eq!(
            prompt
                .seat_with((Role::System, "be terse"), &mut pending)
                .unwrap(),
            Seated::Appended
        );
        assert_eq!(prompt.messages.len(), 2);
        assert_eq!(prompt.messages[1].role, Role::System);
        assert!(pending.is_empty());
        prompt.check_turn_order().unwrap();
    }

    #[test]
    fn test_seat_buffered_note_flushes_on_next_user_turn() {
        // Buffered while the tail was an assistant turn, the note rides the
        // first later seat that produces a legal (user) tail.
        let mut prompt = Prompt::default();
        let mut pending = vec![];
        prompt.seat_with((Role::User, "hi"), &mut pending).unwrap();
        prompt
            .seat_with((Role::Assistant, "hello"), &mut pending)
            .unwrap();
        prompt
            .seat_with((Role::System, "be terse"), &mut pending)
            .unwrap();
        assert!(!pending.is_empty());

        // A new user turn opens the slot; the note follows it.
        prompt
            .seat_with((Role::User, "still there?"), &mut pending)
            .unwrap();
        assert!(pending.is_empty());
        assert_eq!(prompt.messages.len(), 4);
        assert_eq!(prompt.messages[3].role, Role::System);
        prompt.check_turn_order().unwrap();
    }

    /// With nowhere to keep a note, one that has to wait is an error and not
    /// lost.
    #[test]
    fn seat_without_a_buffer_loses_no_note() {
        let mut prompt = Prompt::user("hi");
        let seated = prompt.seat((Role::System, "be terse")).unwrap();
        assert_eq!(seated, Seated::Appended);
        prompt.seat((Role::Assistant, "hello")).unwrap();

        let before = prompt.clone();
        let error = prompt.seat((Role::System, "be polite")).unwrap_err();
        let TurnOrderError::BadTransition { second, .. } = error else {
            panic!("{error:?}");
        };
        assert_eq!(second.content.to_string(), "be polite");
        assert_eq!(prompt, before);

        // This one may go anywhere.
        let effort = SystemMessage::effort(Effort::Low);
        assert_eq!(prompt.seat(effort).unwrap(), Seated::Appended);
        prompt.check_turn_order().unwrap();
    }

    #[test]
    fn test_seat_accumulates_multiple_notes_into_one_turn() {
        // Consecutive system turns are illegal, so notes buffered across rounds
        // travel merged into a single system turn.
        let mut prompt = Prompt::default();
        let mut pending = vec![];
        prompt.seat_with((Role::User, "hi"), &mut pending).unwrap();
        prompt
            .seat_with((Role::Assistant, "hello"), &mut pending)
            .unwrap();
        prompt
            .seat_with((Role::System, "be terse"), &mut pending)
            .unwrap();
        prompt
            .seat_with((Role::System, "and polite"), &mut pending)
            .unwrap();

        prompt
            .seat_with((Role::User, "go on"), &mut pending)
            .unwrap();
        let system = prompt.messages.last().unwrap();
        assert_eq!(system.role, Role::System);
        assert_eq!(system.content.len(), 2);
        prompt.check_turn_order().unwrap();
    }

    #[test]
    fn test_seat_concatenates_onto_a_system_tail() {
        // Two notes seated back-to-back (an agentic loop can do this): the
        // second joins the seated system turn rather than buffering, since
        // consecutive system turns merge into one.
        let mut prompt = Prompt::default();
        let mut pending = vec![];
        prompt.seat_with((Role::User, "hi"), &mut pending).unwrap();
        // First note seats as a fresh system turn after the user tail.
        assert_eq!(
            prompt
                .seat_with((Role::System, "be terse"), &mut pending)
                .unwrap(),
            Seated::Appended
        );
        // Second note lands on the system tail → concatenated in place.
        assert_eq!(
            prompt
                .seat_with((Role::System, "and polite"), &mut pending)
                .unwrap(),
            Seated::Merged
        );
        assert_eq!(prompt.messages.len(), 2);
        assert_eq!(prompt.messages[1].role, Role::System);
        assert_eq!(prompt.messages[1].content.len(), 2);
        assert!(pending.is_empty());
        prompt.check_turn_order().unwrap();
    }

    #[test]
    fn test_seat_system_cannot_open() {
        // A system note into an empty prompt stays buffered — system can never
        // be the first message.
        let mut prompt = Prompt::default();
        let mut pending = vec![];
        assert_eq!(
            prompt
                .seat_with((Role::System, "be terse"), &mut pending)
                .unwrap(),
            Seated::Buffered
        );
        assert!(prompt.messages.is_empty());
        assert!(!pending.is_empty());
    }

    #[test]
    fn test_seat_merge_rejects_trailing_tool_result() {
        // Merging a `tool_result` onto a tail that already carries non-result
        // content would trail the result — rejected constructively, tail
        // untouched (replaces the old example loop's debug_assert).
        use crate::prompt::message::{Block, Content};
        let result: Block = serde_json::from_value(serde_json::json!({
            "type": "tool_result", "tool_use_id": "toolu_1", "content": "12:00"
        }))
        .unwrap();

        let mut prompt = Prompt::default();
        let mut pending = vec![];
        prompt
            .seat_with((Role::User, "what time is it?"), &mut pending)
            .unwrap();

        let err = prompt
            .seat_with((Role::User, Content(vec![result])), &mut pending)
            .unwrap_err();
        assert!(matches!(err, TurnOrderError::ToolResultNotLeading { .. }));
        // The failed merge left the tail as it was.
        assert_eq!(prompt.messages.len(), 1);
        assert_eq!(prompt.messages[0].content.len(), 1);
    }

    #[test]
    fn test_seat_eager_seats_system_after_server_tool_result() {
        // An assistant turn ending in a server-tool result is the one assistant
        // tail a system turn may follow — the note seats immediately.
        use crate::prompt::message::{Block, Content};
        let search_use: Block = serde_json::from_str(include_str!(
            "../test/data/server_tools/server_tool_use.json"
        ))
        .unwrap();
        let search_result: Block = serde_json::from_str(include_str!(
            "../test/data/server_tools/web_search_result.json"
        ))
        .unwrap();

        let mut prompt = Prompt::default();
        let mut pending = vec![];
        prompt
            .seat_with((Role::User, "fetch it"), &mut pending)
            .unwrap();
        prompt
            .seat_with(
                (Role::Assistant, Content(vec![search_use, search_result])),
                &mut pending,
            )
            .unwrap();

        assert_eq!(
            prompt
                .seat_with((Role::System, "note"), &mut pending)
                .unwrap(),
            Seated::Appended
        );
        assert_eq!(prompt.messages.last().unwrap().role, Role::System);
        assert!(pending.is_empty());
        prompt.check_turn_order().unwrap();
    }

    /// `seat` refuses to abandon a paused turn: a user beat after it errors
    /// (the tail is untouched), and a system note buffers.
    #[test]
    fn test_seat_rejects_a_beat_after_a_paused_turn() {
        use crate::prompt::message::{Block, Content};
        let search_use: Block = serde_json::from_str(include_str!(
            "../test/data/server_tools/server_tool_use.json"
        ))
        .unwrap();

        let mut prompt = Prompt::user("search it");
        let mut pending = vec![];
        prompt
            .seat_with(
                (Role::Assistant, Content(vec![search_use])),
                &mut pending,
            )
            .unwrap();

        let err = prompt
            .seat_with((Role::User, "nvm"), &mut pending)
            .unwrap_err();
        assert!(matches!(
            err,
            TurnOrderError::UnfinishedServerToolUse { .. }
        ));
        assert_eq!(prompt.messages.len(), 2);
        assert_eq!(
            prompt
                .seat_with((Role::System, "note"), &mut pending)
                .unwrap(),
            Seated::Buffered
        );
    }

    #[test]
    fn test_seated_advanced() {
        assert!(Seated::Appended.advanced());
        assert!(Seated::Merged.advanced());
        assert!(!Seated::Buffered.advanced());
    }

    #[test]
    fn test_adjacent_assistant_allowed_after_server_tool_use() {
        // A paused server-tool turn followed by its continuation: two adjacent
        // assistant turns are legal because the first carries a server-tool-use
        // block (the `pause_turn` continuation case).
        let paused: message::Message =
            serde_json::from_value(serde_json::json!({
                "role": "assistant",
                "content": [
                    { "type": "text", "text": "searching..." },
                    {
                        "type": "server_tool_use",
                        "id": "srvtoolu_1",
                        "name": "web_search",
                        "input": { "query": "anthropic products" }
                    }
                ]
            }))
            .unwrap();

        let prompt = Prompt::default()
            .add_message((Role::User, "name an Anthropic product"))
            .unwrap()
            .add_message(paused)
            .unwrap()
            .add_message((Role::Assistant, "Claude Code."))
            .unwrap();

        // Both the incremental check (in `push_message`) and the whole-array
        // check must accept it.
        prompt.check_turn_order().unwrap();
        assert_eq!(prompt.messages.len(), 3);
    }

    #[test]
    fn test_adjacent_assistant_rejected_without_server_tool_use() {
        // Two plain assistant turns remain a turn-order error: the exception is
        // gated on a server-tool-use block, so ordinary back-to-back assistant
        // turns are still caught as the programmer error they usually are.
        let err = Prompt::default()
            .add_message((Role::User, "hi"))
            .unwrap()
            .add_message((Role::Assistant, "hello"))
            .unwrap()
            .add_message((Role::Assistant, "hello again"))
            .unwrap_err();
        assert!(matches!(err, TurnOrderError::BadTransition { .. }));
    }

    /// A server's odd reply, with a tool result in the assistant's turn, is
    /// refused where it would come in: the API takes no request with it, so
    /// the conversation would be over. Found by fuzzing: seated twice, a running
    /// one was even out of order by our own rules.
    #[test]
    fn a_tool_result_is_for_user_turns_only() {
        const REPLY: &str = r#"{"id":"msg_1","type":"message","role":"assistant","model":"claude-haiku-4-5","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"Started.","status":"running"}],"stop_reason":"end_turn","stop_sequence":null,"stop_details":{"type":"max_tokens","resumption":{"type":"available","token":"t"}},"usage":{"input_tokens":1,"output_tokens":1}}"#;
        let reply: crate::response::Message =
            serde_json::from_str(REPLY).unwrap();
        let prompt = Prompt::user("Hi!");
        let refused =
            |by: &dyn Fn(&mut Prompt) -> Result<(), TurnOrderError>| {
                let mut after = prompt.clone();
                let error = by(&mut after).unwrap_err();
                assert!(
                    matches!(error, TurnOrderError::MisplacedToolResult { .. }),
                    "{error}"
                );
                assert_eq!(after.messages, prompt.messages);
            };
        refused(&|p| p.seat(reply.clone()).map(drop));
        refused(&|p| p.push_message(reply.clone()).map(drop));
        refused(&|p| p.push_messages([Message::from(reply.clone())]).map(drop));
        refused(&|p| p.resume(&reply).map(drop));
        let mut paused = Prompt::user("Hi!");
        paused.seat((Role::Assistant, "Well,")).unwrap();
        assert!(paused.resume(&reply).is_err());
        assert!(paused.seat(reply.clone()).is_err());

        // Nor from a stream, block by block or whole.
        let block = reply.inner.content[0].clone();
        for event in [
            stream::Event::ContentBlockStart {
                index: 1,
                content_block: block.clone(),
            },
            stream::Event::Message { message: reply },
        ] {
            let error = paused.handle_stream_event(event).unwrap_err();
            assert!(error.to_string().contains("only a user turn"), "{error}");
        }
        assert_eq!(paused.messages.len(), 2);
        paused.check_turn_order().unwrap();
        // One that is in the prompt already is said.
        paused.messages.push((Role::Assistant, [block]).into());
        assert!(paused.check_turn_order().is_err());
    }

    #[test]
    fn test_tool_result_must_lead_user_turn() {
        // The wire requires `tool_result` blocks to lead their user message
        // (#102). `[result, text]` is accepted; `[text, result]` is a 400.
        use crate::prompt::message::{Block, Content};

        let tool_use: Block = serde_json::from_value(serde_json::json!({
            "type": "tool_use", "id": "toolu_1", "name": "get_time", "input": {}
        }))
        .unwrap();
        let result: Block = serde_json::from_value(serde_json::json!({
            "type": "tool_result", "tool_use_id": "toolu_1", "content": "12:00"
        }))
        .unwrap();
        let text = Block::text("here you go");

        let head = || {
            Prompt::default()
                .add_message((Role::User, "what time is it?"))
                .unwrap()
                .add_message((Role::Assistant, Content(vec![tool_use.clone()])))
                .unwrap()
        };

        // Results lead → accepted.
        head()
            .add_message((
                Role::User,
                Content(vec![result.clone(), text.clone()]),
            ))
            .unwrap();

        // A result trailing other content → rejected.
        let err = head()
            .add_message((Role::User, Content(vec![text, result])))
            .unwrap_err();
        assert!(matches!(err, TurnOrderError::ToolResultNotLeading { .. }));
    }

    #[test]
    fn test_client_tool_use_must_be_answered() {
        // A client `tool_use` must be answered by a matching leading
        // `tool_result` in the immediately following user turn (#102).
        use crate::prompt::message::{Block, Content};

        let mk_use = |id: &str| -> Block {
            serde_json::from_value(serde_json::json!({
                "type": "tool_use", "id": id, "name": "get_time", "input": {}
            }))
            .unwrap()
        };
        let mk_result = |id: &str| -> Block {
            serde_json::from_value(serde_json::json!({
                "type": "tool_result", "tool_use_id": id, "content": "ok"
            }))
            .unwrap()
        };

        // Answered → accepted.
        Prompt::default()
            .add_message((Role::User, "go"))
            .unwrap()
            .add_message((Role::Assistant, Content(vec![mk_use("toolu_1")])))
            .unwrap()
            .add_message((Role::User, Content(vec![mk_result("toolu_1")])))
            .unwrap();

        // A plain-text user turn answers nothing → rejected.
        let err = Prompt::default()
            .add_message((Role::User, "go"))
            .unwrap()
            .add_message((Role::Assistant, Content(vec![mk_use("toolu_1")])))
            .unwrap()
            .add_message((Role::User, "no results here"))
            .unwrap_err();
        assert!(matches!(err, TurnOrderError::UnansweredToolUse { .. }));

        // Partial coverage → the error names the unanswered id.
        let err = Prompt::default()
            .add_message((Role::User, "go"))
            .unwrap()
            .add_message((
                Role::Assistant,
                Content(vec![mk_use("toolu_1"), mk_use("toolu_2")]),
            ))
            .unwrap()
            .add_message((Role::User, Content(vec![mk_result("toolu_1")])))
            .unwrap_err();
        match err {
            TurnOrderError::UnansweredToolUse { unanswered, .. } => {
                assert_eq!(unanswered, vec!["toolu_2".to_string()]);
            }
            other => panic!("expected UnansweredToolUse, got {other:?}"),
        }
    }

    #[test]
    fn test_trailing_client_tool_use_is_allowed() {
        // An assistant `tool_use` as the *last* turn has no following turn to
        // answer it, so the pairwise rule does not fire. (Whether a trailing
        // unanswered `tool_use` is itself a wire error is a separate, as-yet
        // unverified question — see the #102 live probe.)
        use crate::prompt::message::{Block, Content};

        let tool_use: Block = serde_json::from_value(serde_json::json!({
            "type": "tool_use", "id": "toolu_1", "name": "get_time", "input": {}
        }))
        .unwrap();

        Prompt::default()
            .add_message((Role::User, "go"))
            .unwrap()
            .add_message((Role::Assistant, Content(vec![tool_use])))
            .unwrap()
            .check_turn_order()
            .unwrap();
    }

    #[test]
    fn test_request_params_serde() {
        let prompt = Prompt::default()
            .service_tier(ServiceTier::StandardOnly)
            .inference_geo(InferenceGeo::Us)
            .billing_policy(BillTo::UserProfile)
            .container("ctr_123")
            .speed(Speed::Fast)
            .diagnostics(Diagnostics::default());

        let json = serde_json::to_value(&prompt).unwrap();
        assert_eq!(json["service_tier"], "standard_only");
        assert_eq!(json["inference_geo"], "us");
        assert_eq!(
            json["billing_policy"],
            serde_json::json!({
                "type": "billing_policy",
                "bill_to": "user_profile"
            })
        );
        assert_eq!(json["container"], "ctr_123");
        assert_eq!(json["speed"], "fast");
        // An explicit `null`: opted in, nothing to compare yet.
        assert_eq!(
            json["diagnostics"],
            serde_json::json!({"previous_message_id": null})
        );

        // Omitted entirely when unset.
        let bare = serde_json::to_value(Prompt::default()).unwrap();
        assert!(bare.get("service_tier").is_none());
        assert!(bare.get("inference_geo").is_none());
        assert!(bare.get("billing_policy").is_none());
        assert!(bare.get("container").is_none());
        assert!(bare.get("speed").is_none());
        assert!(bare.get("diagnostics").is_none());

        // Round-trip.
        let back: Prompt = serde_json::from_value(json).unwrap();
        assert_eq!(back.service_tier, Some(ServiceTier::StandardOnly));
        assert_eq!(back.inference_geo, Some(InferenceGeo::Us));
        assert_eq!(back.billing_policy, Some(BillTo::UserProfile.into()));
        assert_eq!(back.container, Some("ctr_123".into()));
        assert_eq!(back.speed, Some(Speed::Fast));
        assert_eq!(back.diagnostics, Some(Diagnostics::default()));
    }

    /// Each value both ways, one this crate doesn't know included. `self`
    /// and an omitted `bill_to` were both accepted live (2026-12-23).
    #[test]
    fn geo_and_bill_to_round_trip() {
        for (geo, wire) in [
            (InferenceGeo::Global, "global"),
            (InferenceGeo::Us, "us"),
            (InferenceGeo::Other("mars".into()), "mars"),
        ] {
            assert_eq!(serde_json::to_value(&geo).unwrap(), wire);
            let back: InferenceGeo =
                serde_json::from_value(wire.into()).unwrap();
            assert_eq!(back, geo);
        }
        for (bill_to, wire) in [
            (BillTo::Organization, "self"),
            (BillTo::UserProfile, "user_profile"),
            (BillTo::Other("mars".into()), "mars"),
        ] {
            assert_eq!(serde_json::to_value(&bill_to).unwrap(), wire);
            let back: BillTo = serde_json::from_value(wire.into()).unwrap();
            assert_eq!(back, bill_to);
        }
        let omitted: BillingPolicy =
            serde_json::from_str(r#"{"type":"billing_policy"}"#).unwrap();
        assert_eq!(omitted, BillTo::Organization.into());
    }

    #[test]
    fn test_auto_cache_serde() {
        // Top-level `cache_control` — the automatic-caching request param.
        let json =
            serde_json::to_value(Prompt::default().auto_cache().unwrap())
                .unwrap();
        assert_eq!(json["cache_control"]["type"], "ephemeral");
        assert!(json["cache_control"].get("ttl").is_none());

        let json =
            serde_json::to_value(Prompt::default().auto_cache_1h().unwrap())
                .unwrap();
        assert_eq!(json["cache_control"]["type"], "ephemeral");
        assert_eq!(json["cache_control"]["ttl"], "1h");

        // Omitted entirely when unset — the wire shape of every existing
        // prompt is unchanged.
        let bare = serde_json::to_value(Prompt::default()).unwrap();
        assert!(bare.get("cache_control").is_none());

        // Round-trip.
        let back: Prompt = serde_json::from_value(serde_json::json!({
            "model": "claude-haiku-4-5",
            "messages": [],
            "max_tokens": 4096,
            "cache_control": {"type": "ephemeral"}
        }))
        .unwrap();
        assert!(back.cache_control.is_some());
    }

    #[test]
    fn test_system_message_serde_roundtrip() {
        let message: message::Message =
            (Role::System, "operator policy").into();
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(json["role"], "system");
        let back: message::Message = serde_json::from_value(json).unwrap();
        assert_eq!(back.role, Role::System);
    }

    #[test]
    fn test_add_messages() {
        let mut request = Prompt::default();
        request = request.add_messages(create_test_messages()).unwrap();
        assert_eq!(request.messages, create_test_messages());
    }

    /// A pre-warm asks for nothing, ends in a turn the API can take and
    /// marks what the real request shares with it.
    #[test]
    fn prewarm() {
        let json = |p: &Prompt| serde_json::to_value(p).unwrap();
        let shared = Prompt::default()
            .model(Id::Haiku45)
            .system("A long manual.");

        // The body the capture in `test/data/prewarm` answered, but for its
        // longer manual.
        let warm = shared.clone().cache().prewarm().unwrap();
        let wire: serde_json::Value = serde_json::from_str(
            r#"{"model":"claude-haiku-4-5","max_tokens":0,"system":[
                {"type":"text","text":"A long manual.",
                 "cache_control":{"type":"ephemeral"}}],
                "messages":[{"role":"user","content":[
                    {"type":"text","text":"warmup"}]}]}"#,
        )
        .unwrap();
        assert_eq!(json(&warm), wire);
        assert_eq!(json(&serde_json::from_value(wire).unwrap()), json(&warm));

        // The automatic slot would land on the placeholder.
        let auto = shared.clone().auto_cache_1h().unwrap();
        let warm = auto.prewarm().unwrap();
        assert_eq!(warm.cache_control, None);
        let marked = shared.clone().cache_1h().unwrap();
        assert_eq!(warm.system, marked.system);
        warm.check_turn_order().unwrap();
        warm.check_cache().unwrap();
        assert!(auto.cache_control.is_some(), "the prompt is left alone");

        // With a turn to answer, it is the request itself, less the tokens.
        let asked = auto.add_message((Role::User, "Hi!")).unwrap().stream();
        let warm = asked
            .clone()
            .fallback_credit_token("spent")
            .resumption(ResumptionToken::from("spent"))
            .prewarm()
            .unwrap();
        assert_eq!(warm.messages, asked.messages);
        assert_eq!(warm.cache_control, asked.cache_control);
        assert_eq!((warm.max_tokens, warm.stream), (0, None));
        assert_eq!(warm.fallback_credit_token, None);
        assert!(warm.is_resumable() && warm.resumption_token().is_none());

        // Between turns, the last reply is the end of what is shared.
        let answered = asked.add_message((Role::Assistant, "Hello.")).unwrap();
        let warm = answered.prewarm().unwrap();
        assert_eq!(warm.messages.len(), 3);
        assert!(warm.messages[1].has_cache());
        warm.check_turn_order().unwrap();

        // A frozen prompt warms its own prefix.
        let cached = CachedPrompt::cached(shared);
        assert_eq!(cached.prewarm().unwrap().system, cached.system);
    }

    /// The automatic slot goes on the last block that takes a marker, however
    /// far back.
    #[test]
    fn prewarm_marks_the_nearest_block_that_can_be() {
        use message::Block;

        let base = || {
            Prompt::default()
                .add_tool(CustomMethodDef::simple("a", "a"))
                .system("A long manual.")
                .auto_cache()
                .unwrap()
        };
        let searched: Message = serde_json::from_str(
            r#"{"role":"assistant","content":[
                {"type":"text","text":"Let me look."},
                {"type":"server_tool_use","id":"srvtoolu_1",
                 "name":"tool_search_tool_regex","input":{"pattern":"w"}},
                {"type":"tool_search_tool_result","tool_use_id":"srvtoolu_1",
                 "content":{"type":"tool_search_tool_search_result",
                            "tool_references":[]}}]}"#,
        )
        .unwrap();
        let thought: Message = serde_json::from_str(
            r#"{"role":"assistant","content":[
                {"type":"text","text":"Yes."},
                {"type":"thinking","thinking":"","signature":"c2ln"}]}"#,
        )
        .unwrap();
        let block = |at| Breakpoint::Block(at);
        let after = |turn| {
            let prompt = base().add_message((Role::User, "Hi!")).unwrap();
            prompt.add_message(turn).unwrap()
        };
        let effort = SystemMessage::effort(Effort::Low);
        let mut deferred = CustomMethodDef::simple("b", "b");
        deferred.defer_loading = Some(true);
        let bare = Prompt {
            system: Some(Content(vec![])),
            ..base().add_tool(deferred)
        };

        for (name, prompt, at) in [
            (
                "a server tool's result",
                after(searched),
                block(BlockIndex::Message((1, 2))),
            ),
            (
                "trailing thinking",
                after(thought),
                block(BlockIndex::Message((1, 0))),
            ),
            (
                "only an effort",
                base().add_message(effort).unwrap(),
                block(BlockIndex::System(0)),
            ),
            // The last tool, but for a deferred one, which takes none.
            ("an empty system prompt", bare, Breakpoint::Tool(0)),
        ] {
            let warm = prompt.prewarm().unwrap();
            assert_eq!(warm.cache_control, None, "{name}");
            assert_eq!(warm.cache_markers(), 1, "{name}");
            let marked = match at {
                Breakpoint::Tool(i) => {
                    warm.tools.as_ref().unwrap()[i].is_cached()
                }
                Breakpoint::Block(BlockIndex::System(i)) => {
                    warm.system.as_ref().unwrap()[i].is_cached()
                }
                Breakpoint::Block(BlockIndex::Message((m, b))) => {
                    warm.messages[m].content[b].is_cached()
                }
                Breakpoint::Auto => unreachable!(),
            };
            assert!(marked, "{name}: {at}");
            warm.check_cache().unwrap();
            let last: &Block = &warm.messages.last().unwrap().content[0];
            assert_eq!(last.to_string(), "warmup");
        }
    }

    /// What is part of the prefix, or of who pays, is what the real request
    /// has. A call that still runs is no hindrance: `max_tokens` 0 over a
    /// `running` result is the documented way to keep the cache through a long
    /// wait, and the API took it (Haiku 5.5, 2026-12-23).
    #[test]
    fn prewarm_keeps_what_the_request_has() {
        let prompt = Prompt::user("Run the tests.")
            .system("A long manual.")
            .add_tool(CustomMethodDef::simple("test", "Run the tests."))
            .add_tool(tool::Wait::default().max_wait_seconds(600))
            .add_mcp_server(tool::McpServer::new("w", "https://w.example/"))
            .add_tool(tool::McpToolset::new("w"))
            .billing_policy(BillTo::UserProfile)
            .auto_cache()
            .unwrap();
        let call = tool::Use::new("test", json!({})).with_id("a");
        let running = prompt
            .add_message(call)
            .unwrap()
            .add_message(tool::Result::running("a", "Started."))
            .unwrap();
        let warm = running.prewarm().unwrap();
        let expected = Prompt {
            max_tokens: 0,
            ..running.clone()
        };
        assert!(warm == expected, "{warm:?}");

        // As it does once the model has answered.
        let answered =
            running.add_message((Role::Assistant, "It runs.")).unwrap();
        let warm = answered.prewarm().unwrap();
        assert_eq!(warm.messages.len(), answered.messages.len() + 1);
        warm.check_turn_order().unwrap();
    }

    #[test]
    fn prewarm_refuses_what_it_cannot_warm() {
        // No breakpoint, or an automatic one with nothing to go on.
        for prompt in [
            Prompt::default().system("A long manual."),
            Prompt::user("Hi!"),
            Prompt::default().auto_cache().unwrap(),
        ] {
            let error = prompt.prewarm().unwrap_err();
            assert!(matches!(error, PrewarmError::NothingToCache), "{error}");
        }

        let prompt = Prompt::user("Hi!").system("A long manual.").cache();
        let call = tool::Use::new("n", json!({})).with_id("a");
        let calls = prompt.clone().add_message(call).unwrap();
        let error = calls.prewarm().unwrap_err();
        assert_eq!(
            error.to_string(),
            "the last turn isn't over: no result yet for a"
        );

        // Nor over a call the API has yet to run: it would, and answer
        // (probed on Haiku 5.5, 2026-12-23).
        let mcp: message::Block = serde_json::from_str(
            r#"{"type":"mcp_tool_use","id":"m","name":"read","input":{},
                "server_name":"wiki"}"#,
        )
        .unwrap();
        let mine =
            message::Block::from(tool::Use::new("n", json!({})).with_id("a"));
        let paused = prompt
            .clone()
            .add_message((Role::Assistant, vec![mcp.clone()]))
            .unwrap();
        let waiting = prompt
            .clone()
            .add_messages([
                Message::from((Role::Assistant, vec![mcp, mine])),
                tool::Result::new("a", "x").into(),
            ])
            .unwrap();
        for (prompt, ids) in [
            (paused, vec!["m"]),
            (
                Prompt {
                    messages: waiting.messages[..2].to_vec(),
                    ..waiting.clone()
                },
                vec!["a", "m"],
            ),
            (waiting, vec!["m"]),
        ] {
            let Err(PrewarmError::Unfinished { calls }) = prompt.prewarm()
            else {
                panic!("{:?}", prompt.messages);
            };
            assert_eq!(calls, ids);
        }

        let next = prompt
            .add_messages([(Role::Assistant, "Hello."), (Role::User, "And?")])
            .unwrap();
        let on_thread = next.on_thread(Some("msg_1".into()));
        assert!(matches!(
            on_thread.prewarm(),
            Err(PrewarmError::ThreadContinue)
        ));
        assert!(next.prewarm().is_ok());
    }

    #[test]
    fn test_set_max_tokens() {
        let request = Prompt::default().max_tokens(1024);
        assert_eq!(request.max_tokens, 1024);
    }

    #[test]
    fn test_metadata() {
        let request = Prompt::default()
            .metadata([("key", "value"), ("key2", "value2")])
            .unwrap();
        assert_eq!(request.metadata.get("key").unwrap(), "value");
        assert_eq!(request.metadata.get("key2").unwrap(), "value2");
    }

    #[test]
    fn test_add_metadata() {
        let request = Prompt::default().add_metadata("key", "value").unwrap();
        assert_eq!(request.metadata.get("key").unwrap(), "value");
    }

    #[test]
    fn test_set_stop_sequences() {
        let request = Prompt::default().stop_sequences(STOP_SEQUENCES);
        assert_eq!(request.stop_sequences.unwrap(), STOP_SEQUENCES);
    }

    #[test]
    fn test_add_stop_sequence() {
        let mut request = Prompt::default();
        request = request.add_stop_sequence(STOP_SEQUENCES[0]);
        assert_eq!(request.stop_sequences.as_ref().unwrap().len(), 1);
        assert_eq!(request.stop_sequences.unwrap()[0], STOP_SEQUENCES[0]);
    }

    #[test]
    fn test_add_stop_sequences() {
        let mut request = Prompt::default();
        request = request.add_stop_sequences(STOP_SEQUENCES);
        assert_eq!(request.stop_sequences.unwrap().len(), 2);
    }

    #[test]
    fn test_system() {
        let request = Prompt::default().system("system");
        assert_eq!(request.system.unwrap().to_string(), "system");
    }

    // End of GitHub Copilot tests.

    #[test]
    fn test_add_system_block() {
        // Test with a system prompt. The call to cache should affect the final
        // Block in the system prompt.
        let request = Prompt::default()
            .add_system("Do this.") // Will add a system Content block
            .add_system("And then do this.");

        assert_eq!(
            request.system.as_ref().unwrap().to_string(),
            "Do this.\n\nAnd then do this."
        );
    }

    #[test]
    fn test_cache() {
        // Test with nothing to cache. This should be a no-op.
        let request = Prompt::default().cache();
        assert!(request == Prompt::default());

        // Test with no system prompt or messages that the call to cache affects
        // the tools.
        let request = Prompt::default().add_tool(CustomMethodDef {
            name: "ping".into(),
            description: "Ping a server.".into(),
            schema: json!({}),
            cache_control: None,
            strict: None,
            defer_loading: None,
            eager_input_streaming: None,
            input_examples: None,
            allowed_callers: None,
        });

        assert!(!request.tools.as_ref().unwrap().last().unwrap().is_cached());

        let mut request = request.cache();

        assert!(request.tools.as_ref().unwrap().last().unwrap().is_cached());

        // remove the cache breakpoint
        // TODO: add an un_cache method? set_cache?
        request
            .tools
            .as_mut()
            .unwrap()
            .last_mut()
            .unwrap()
            .as_method_mut()
            .unwrap()
            .cache_control = None;

        // Test with a system prompt. The call to cache should affect the final
        // Block in the system prompt.
        let request = request
            .add_system("Do this.") // Will add a system Content block
            .add_system("And then do this.")
            .cache();

        assert!(request.system.as_ref().unwrap().last().unwrap().is_cached());
        // ensure the tools are not affected
        assert!(!request.tools.as_ref().unwrap().last().unwrap().is_cached());

        // Test with messages. The call to cache should affect the last message.
        let request = request
            .add_message(Message::new(Role::User, Content::text("Hello")))
            .unwrap()
            .add_message(Message::new(Role::Assistant, Content::text("Hi")))
            .unwrap()
            .cache();

        // The first message should not be cached — cache() only touches the
        // last message.
        assert!(
            !request
                .messages
                .first()
                .unwrap()
                .content
                .last()
                .unwrap()
                .is_cached()
        );

        // The last message's final block should now be cached.
        assert!(
            request
                .messages
                .last()
                .unwrap()
                .content
                .last()
                .unwrap()
                .is_cached()
        );
    }

    /// The smallest body the API accepts: `model`, `messages`, `max_tokens`.
    const MINIMAL: &str = r#"{
        "model": "claude-haiku-4-5",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "Hi"}]}
        ],
        "max_tokens": 32
    }"#;

    #[test]
    fn test_serde_minimal_roundtrips() {
        let prompt = crate::utils::roundtrip::<Prompt>(MINIMAL);
        assert_eq!(prompt.max_tokens, 32);
        assert_eq!(prompt.messages.len(), 1);
        assert!(prompt.system.is_none());
        assert!(prompt.metadata.is_empty());

        // And the builder's default serializes all three, so it loads back.
        let json = serde_json::to_string(&Prompt::default()).unwrap();
        assert_eq!(
            serde_json::from_str::<Prompt>(&json).unwrap(),
            Prompt::default()
        );
    }

    #[test]
    fn test_serde_requires_model_messages_max_tokens() {
        // Anthropic 400s with "<field>: Field required"; we fail to
        // deserialize, naming the same field.
        for field in ["model", "messages", "max_tokens"] {
            let mut body: serde_json::Value =
                serde_json::from_str(MINIMAL).unwrap();
            body.as_object_mut().unwrap().remove(field);
            let err = serde_json::from_value::<Prompt>(body).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!("missing field `{field}`"),
                "{field}"
            );
        }

        // An empty body no longer silently becomes a 4096-token request.
        assert!(serde_json::from_str::<Prompt>("{}").is_err());
    }

    #[test]
    fn test_serde_json_fields() {
        let default = Prompt::default();
        let json = dbg!(serde_json::to_string_pretty(&default).unwrap());
        let value = serde_json::from_str::<serde_json::Value>(&json).unwrap();

        if let serde_json::Value::Object(map) = value {
            assert_eq!(map.len(), 3);
            assert!(map.contains_key("model"));
            assert!(map.contains_key("max_tokens"));
            assert!(map.contains_key("messages"));
        } else {
            panic!("Expected an object.");
        }
    }

    #[test]
    fn test_output_config_defaults_to_none() {
        let prompt = Prompt::default();
        assert!(prompt.output_config.is_none());
        // And is elided from serialized form.
        let json = serde_json::to_string(&prompt).unwrap();
        assert!(!json.contains("output_config"));
    }

    #[test]
    fn test_output_config_builder_and_roundtrip() {
        let schema = json!({
            "type": "object",
            "properties": { "support": { "type": "boolean" } },
            "required": ["support"],
            "additionalProperties": false,
        });
        let prompt = Prompt::default().json_schema(schema.clone());
        let cfg = prompt.output_config.as_ref().unwrap();
        assert!(cfg.format.as_ref().unwrap().is_json_schema());

        // Wire shape matches Anthropic's `output_config.format` exactly.
        let value = serde_json::to_value(&prompt).unwrap();
        assert_eq!(
            value["output_config"],
            json!({
                "format": {
                    "type": "json_schema",
                    "schema": schema,
                }
            })
        );

        // Roundtrip.
        let back = serde_json::from_value::<Prompt>(value).unwrap();
        assert_eq!(back.output_config, prompt.output_config);
    }

    #[test]
    fn test_output_config_accepts_into_impls() {
        // From<serde_json::Value>
        let from_value: Prompt =
            Prompt::default().output_config(json!({"type": "object"}));
        assert!(from_value.output_config.is_some());

        // From<JsonSchemaFormat>
        let from_format = Prompt::default().output_config(JsonSchemaFormat {
            schema: json!({"type": "object"}),
        });
        assert!(from_format.output_config.is_some());

        // Explicit OutputConfig.
        let explicit = Prompt::default().output_config(
            OutputConfig::json_schema(json!({"type": "object"})),
        );
        assert!(explicit.output_config.is_some());
    }

    #[test]
    fn test_structured_output_from_type() {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct VoteIntent {
            post_id: String,
            support: bool,
            rationale: String,
        }

        let prompt = Prompt::default().structured_output::<VoteIntent>();
        let cfg = prompt.output_config.as_ref().unwrap();
        let Some(OutputFormat::JsonSchema(JsonSchemaFormat { schema })) =
            &cfg.format
        else {
            panic!("expected json_schema format, got {:?}", cfg.format);
        };
        assert_eq!(
            schema.get("additionalProperties"),
            Some(&serde_json::Value::Bool(false))
        );
        let props = schema.get("properties").unwrap().as_object().unwrap();
        for name in ["post_id", "support", "rationale"] {
            assert!(props.contains_key(name), "missing property: {name}");
        }
    }

    #[test]
    fn test_effort_composes_with_format_either_order() {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Out {
            answer: String,
        }

        // effort then format.
        let a = Prompt::default()
            .effort(Effort::Low)
            .structured_output::<Out>();
        let cfg = a.output_config.as_ref().unwrap();
        assert_eq!(cfg.effort, Some(Effort::Low));
        assert!(cfg.format.is_some(), "format clobbered by effort-first");

        // format then effort.
        let b = Prompt::default()
            .structured_output::<Out>()
            .effort(Effort::Max);
        let cfg = b.output_config.as_ref().unwrap();
        assert_eq!(cfg.effort, Some(Effort::Max));
        assert!(cfg.format.is_some(), "format clobbered by effort-last");

        // effort-only: no format, serializes without a format key.
        let c = Prompt::default().effort(Effort::Medium);
        let json = serde_json::to_value(&c).unwrap();
        assert_eq!(json["output_config"], json!({ "effort": "medium" }));
    }

    #[derive(serde::Serialize, schemars::JsonSchema)]
    struct Triage {
        component: String,
        is_regression: bool,
    }

    #[test]
    fn test_add_examples_sets_config_and_pairs() {
        let ex = Triage {
            component: "auth-ui".into(),
            is_regression: true,
        };
        // Serialize before the move so we can assert the assistant turn.
        let expected = serde_json::to_string(&ex).unwrap();

        let prompt = Prompt::default()
            .add_examples([("login broken on safari", ex)])
            .unwrap();

        // output_config is seeded from the exemplar type `A`.
        let cfg = prompt.output_config.as_ref().unwrap();
        let Some(OutputFormat::JsonSchema(JsonSchemaFormat { schema })) =
            &cfg.format
        else {
            panic!("expected json_schema format, got {:?}", cfg.format);
        };
        let props = schema.get("properties").unwrap().as_object().unwrap();
        assert!(props.contains_key("component"));

        // Exactly one (User input, Assistant JSON) pair, in order.
        assert_eq!(prompt.messages.len(), 2);
        assert_eq!(
            prompt.messages[0],
            (Role::User, "login broken on safari").into()
        );
        assert_eq!(
            prompt.messages[1],
            (Role::Assistant, expected.as_str()).into()
        );
    }

    #[test]
    fn test_add_examples_turn_order_error() {
        // A user turn already at the tail collides with the first example's
        // user turn, and the prompt is left unmodified.
        let err = Prompt::default()
            .add_message((Role::User, "real question"))
            .unwrap()
            .add_examples([(
                "example input",
                Triage {
                    component: "x".into(),
                    is_regression: false,
                },
            )])
            .unwrap_err();
        assert!(matches!(err, ExamplesError::TurnOrder(_)));
    }

    #[test]
    fn test_add_examples_clobbers_output_config() {
        // An explicitly-set config is overwritten by the exemplar's schema,
        // even when no examples are supplied.
        let prompt = Prompt::default()
            .json_schema(serde_json::json!({ "type": "object" }))
            .add_examples(std::iter::empty::<(&str, Triage)>())
            .unwrap();

        let cfg = prompt.output_config.as_ref().unwrap();
        let Some(OutputFormat::JsonSchema(JsonSchemaFormat { schema })) =
            &cfg.format
        else {
            panic!("expected json_schema format, got {:?}", cfg.format);
        };
        let props = schema.get("properties").unwrap().as_object().unwrap();
        assert!(props.contains_key("is_regression"));
        assert!(prompt.messages.is_empty());
    }

    #[test]
    fn test_tools() {
        // A tool can be added from a json object. This is fallible. It must
        // deserialize into a Tool.
        let json_tool = json!({
            "name": "ping2",
            "description": "Ping a server. Part deux.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "host": {
                        "type": "string",
                        "description": "The host to ping."
                    }
                },
                "required": ["host"]
            }
        });

        let schema = json_tool["input_schema"].clone();

        // A tool can be created from a Tool itself. This is infallible, however
        // the API might reject the request if the tool is invalid. There is
        // currently no schema validation in this crate.
        let tool = CustomMethodDef {
            name: "ping".into(),
            description: "Ping a server.".into(),
            schema: schema.clone(),
            cache_control: None,
            strict: None,
            defer_loading: None,
            eager_input_streaming: None,
            input_examples: None,
            allowed_callers: None,
        };

        let request = Prompt::default()
            .tools([tool])
            .try_add_tool(json_tool)
            .unwrap();

        let methods = request.tools.as_ref().unwrap();
        let method = |i: usize| methods[i].as_method().unwrap();
        assert_eq!(methods.len(), 2);
        assert_eq!(method(0).name, "ping");
        assert_eq!(method(1).name, "ping2");
        assert_eq!(method(0).description, "Ping a server.");
        assert_eq!(method(1).description, "Ping a server. Part deux.");
        assert_eq!(method(0).schema, schema);

        // Test with a fallible tool. This should fail.

        let invalid = json!({
            "potato": "ping3",
            "description": "Ping a server. Part trois.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "host": {
                        "type": "string",
                        "description": "The host to ping."
                    }
                },
                "required": ["host"]
            }
        });
        let err = Prompt::default().try_add_tool(invalid.clone());
        if let Err(e) = err {
            assert_eq!(e.to_string(), "missing field `name`");
        } else {
            panic!("Expected an error.");
        }

        let err = Prompt::default().try_tools([invalid]);
        if let Err(e) = err {
            assert_eq!(e.to_string(), "missing field `name`");
        } else {
            panic!("Expected an error.");
        }
    }

    // A received prompt parses whatever its tools' property order: Anthropic
    // accepts interleaved schemas, and blallama deserializes `Json<Prompt>`.
    #[test]
    fn prompt_with_interleaved_tool_round_trips() {
        let prompt: Prompt = crate::utils::roundtrip(include_str!(
            "../test/data/interleaved_tool.prompt.json"
        ));

        let method = prompt.tools.as_ref().unwrap()[0].as_method().unwrap();
        let mut keys: Vec<&str> = method.schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        // Order is exact under `schema-order`; without it `preserve_order`
        // may still be on elsewhere in the graph, so only the set is pinned.
        #[cfg(feature = "schema-order")]
        assert_eq!(keys, ["zulu", "alpha", "mike"]);
        keys.sort_unstable();
        assert_eq!(keys, ["alpha", "mike", "zulu"]);
    }

    #[test]
    fn test_temperature() {
        let request = Prompt::default().temperature(0.5);
        assert_eq!(request.temperature, Some(0.5));
    }

    #[test]
    #[allow(unused_variables)] // because the compiler is silly sometimes
    fn test_tool_choice() {
        let choice = tool::Choice::any();
        let request = Prompt::default().tool_choice(choice);
        assert!(matches!(
            request.tool_choice,
            Some(tool::Choice::Any { .. })
        ));
    }

    #[test]
    fn test_top_k() {
        let request = Prompt::default().top_k(NonZeroU16::new(5).unwrap());
        assert_eq!(request.top_k, Some(NonZeroU16::new(5).unwrap()));
    }

    #[test]
    fn test_top_p() {
        let request = Prompt::default().top_p(0.5);
        assert_eq!(request.top_p, Some(0.5));
    }

    #[test]
    #[cfg(feature = "markdown")]
    fn test_markdown() {
        use crate::markdown::{Markdown, ToMarkdown};

        let request = Prompt::default()
            .tools([CustomMethodDef {
                name: "ping".into(),
                description: "Ping a server.".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "host": {
                            "type": "string",
                            "description": "The host to ping."
                        }
                    },
                    "required": ["host"]
                }),
                cache_control: None,
                strict: None,
                defer_loading: None,
                eager_input_streaming: None,
                input_examples: None,
                allowed_callers: None,
            }])
            .system("You are a very succinct assistant.")
            .messages([
                Message::new(Role::User, Content::text("Hello")),
                Message::new(Role::Assistant, Content::text("Hi")),
                Message::new(Role::User, Content::text("Call a tool.")),
                tool::Use::new(
                    "ping",
                    json!({
                        "host": "example.com"
                    }),
                )
                .with_id("abc123")
                .into(),
                tool::Result::new("abc123", "Pinging example.com.").into(),
                Message::new(Role::Assistant, Content::text("Done.")),
            ])
            .unwrap();

        let markdown: Markdown = request.markdown_verbose().unwrap();

        // OpenAI format. Anthropic doesn't have a "system" or "tool" role but
        // we generate markdown like this because it's easier to read. The user
        // does not submit a tool result, so it's confusing if the header is
        // "User".
        let expected = "### System { role=system }\n\nYou are a very succinct assistant.\n\n### User { role=user }\n\nHello\n\n### Assistant { role=assistant }\n\nHi\n\n### User { role=user }\n\nCall a tool.\n\n### Assistant { role=assistant }\n\n````json\n{\"type\":\"tool_use\",\"id\":\"abc123\",\"name\":\"ping\",\"input\":{\"host\":\"example.com\"}}\n````\n\n### Tool { role=tool }\n\n````json\n{\"type\":\"tool_result\",\"tool_use_id\":\"abc123\",\"content\":[{\"type\":\"text\",\"text\":\"Pinging example.com.\"}],\"is_error\":false}\n````\n\n### Assistant { role=assistant }\n\nDone.";

        assert_eq!(markdown.as_ref(), expected);
    }

    /// Wire-shaped input for [`Prompt::handle_stream_event`].
    fn event(json: &str) -> stream::Event {
        serde_json::from_str(json).unwrap()
    }

    const MESSAGE_START: &str = r#"{"type":"message_start","message":{"id":"msg_014p7gG3wDgGV9EUtLvnow3U","type":"message","role":"assistant","model":"claude-3-haiku-20240307","stop_sequence":null,"usage":{"input_tokens":472,"output_tokens":2},"content":[],"stop_reason":null}}"#;
    const TEXT_START: &str = r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#;
    const TEXT_DELTA: &str = r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#;
    const BLOCK_STOP: &str = r#"{"type":"content_block_stop","index":0}"#;

    /// A prompt with the user's turn, ready for a response.
    fn asked() -> Prompt {
        Prompt::default()
            .add_message((Role::User, "Hello"))
            .unwrap()
    }

    /// A prompt `message_start` has opened a turn on, with no blocks yet.
    fn started() -> Prompt {
        let mut prompt = asked();
        prompt.handle_stream_event(event(MESSAGE_START)).unwrap();
        prompt
    }

    #[test]
    fn stream_events_assemble_the_turn() {
        let mut prompt = started();
        for json in [TEXT_START, TEXT_DELTA, BLOCK_STOP] {
            prompt.handle_stream_event(event(json)).unwrap();
        }
        let last = prompt.messages.last().unwrap();
        assert_eq!(last.role, Role::Assistant);
        assert_eq!(last.content.to_string(), "Hi");
    }

    #[test]
    fn delta_with_no_open_block_is_an_error() {
        let mut prompt = started();
        let error = prompt.handle_stream_event(event(TEXT_DELTA)).unwrap_err();
        assert!(
            matches!(
                &error,
                ApplyEventError::NoBlock {
                    event: stream::Event::ContentBlockDelta { index: 0, .. }
                }
            ),
            "{error:?}"
        );
        assert!(prompt.messages.last().unwrap().content.is_empty());
    }

    #[test]
    fn stop_with_no_open_block_is_an_error() {
        let mut prompt = started();
        let error = prompt.handle_stream_event(event(BLOCK_STOP)).unwrap_err();
        assert!(
            matches!(
                &error,
                ApplyEventError::NoBlock {
                    event: stream::Event::ContentBlockStop { index: 0, .. }
                }
            ),
            "{error:?}"
        );
    }

    #[test]
    fn block_index_past_the_end_is_an_error() {
        let mut prompt = started();
        prompt.handle_stream_event(event(TEXT_START)).unwrap();

        // A second block must start at 1, a delta or stop is for block 0.
        let start = r#"{"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}"#;
        let delta = r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hi"}}"#;
        let stop = r#"{"type":"content_block_stop","index":1}"#;
        for (json, actual, max) in [(start, 2, 1), (delta, 1, 0), (stop, 1, 0)]
        {
            match prompt.handle_stream_event(event(json)) {
                Err(ApplyEventError::UnexpectedIndex {
                    actual: a,
                    max: m,
                    ..
                }) => assert_eq!((a, m), (actual, max), "{json}"),
                other => panic!("{json}: expected UnexpectedIndex: {other:?}"),
            }
        }
        // Nothing was applied: the one block is still empty.
        assert_eq!(prompt.messages.last().unwrap().content.len(), 1);
        assert_eq!(prompt.messages.last().unwrap().content.to_string(), "");
    }

    /// Several calls in a row, whose raw events `with_tool_use` swallows: a
    /// computer use batch, and what the other kinds of call come as.
    #[tokio::test]
    async fn adjacent_assembled_calls_are_all_kept() {
        use crate::stream::{Event, FilterExt, Stream};
        use futures::TryStreamExt;

        for (jsonl, calls) in [
            (
                include_str!(
                    "../test/data/toolsets/computer_batch.sse.stream.jsonl"
                ),
                5,
            ),
            (
                include_str!("../test/data/waiting/mixed.sse.stream.jsonl"),
                2,
            ),
        ] {
            let mut prompt = asked();
            let mut stream =
                std::pin::pin!(Stream::replay(jsonl).with_tool_use());
            while let Some(event) = stream.try_next().await.unwrap() {
                prompt.handle_stream_event(event).unwrap();
            }
            let turn = prompt.messages.pop().unwrap();
            let whole = crate::stream::tests::assembled(jsonl);
            assert_eq!(turn.content, whole.inner.content);
            let is_call = |b: &&message::Block| {
                b.tool_use().or(b.server_side_use()).is_some()
            };
            assert_eq!(turn.content.iter().filter(is_call).count(), calls);
        }

        // The same call twice is one, as when `with_message` ran as well.
        let call = |id: &'static str| {
            crate::tool::Use::new("search", json!({})).with_id(id)
        };
        let mcp = |id| Event::McpToolUse {
            tool_use: call(id),
            server_name: "wiki".into(),
        };
        let server = |id| Event::ServerToolUse { tool_use: call(id) };
        let mut prompt = asked();
        prompt.handle_stream_event(event(MESSAGE_START)).unwrap();
        for event in [mcp("a"), mcp("a"), mcp("b"), server("c"), server("d")] {
            prompt.handle_stream_event(event).unwrap();
        }
        let turn = prompt.messages.last().unwrap();
        let ids: Vec<_> = turn
            .content
            .iter()
            .map(|b| b.server_side_use().unwrap().id.as_ref())
            .collect();
        assert_eq!(ids, ["a", "b", "c", "d"]);
    }

    #[test]
    fn events_before_message_start_are_errors() {
        // Every event that applies to the response's turn: the API's, and the
        // ones `with_message` / `with_tool_use` assemble.
        let events = || {
            let message = r#"{"id":"msg_014p7gG3wDgGV9EUtLvnow3U","type":"message","role":"assistant","model":"claude-3-haiku-20240307","stop_sequence":null,"usage":{"input_tokens":472,"output_tokens":2},"content":[{"type":"text","text":"Hi"}],"stop_reason":"end_turn"}"#;
            let call = crate::tool::Use::new(
                "ping",
                serde_json::Value::Object(Default::default()),
            )
            .with_id("toolu_01");
            [
                event(TEXT_START),
                event(TEXT_DELTA),
                event(BLOCK_STOP),
                stream::Event::Message {
                    message: serde_json::from_str(message).unwrap(),
                },
                stream::Event::ToolUse {
                    tool_use: call.clone(),
                },
                stream::Event::ServerToolUse { tool_use: call },
            ]
        };

        // No messages at all.
        for event in events() {
            let mut prompt = Prompt::default();
            match prompt.handle_stream_event(event) {
                Err(ApplyEventError::EmptyPrompt { .. }) => {}
                other => panic!("expected EmptyPrompt: {other:?}"),
            }
            assert!(prompt.messages.is_empty());
        }

        // The user's turn, no `message_start`: nothing is written into it.
        for event in events() {
            let mut prompt = asked();
            match prompt.handle_stream_event(event) {
                Err(ApplyEventError::ExpectedAssistant {
                    last: Role::User,
                    ..
                }) => {}
                other => panic!("expected ExpectedAssistant: {other:?}"),
            }
            assert_eq!(prompt.messages, asked().messages);
        }
    }

    #[test]
    fn push_delta_onto_empty_content_is_an_error() {
        let mut content = Content(vec![]);
        assert!(matches!(
            content.push_delta(stream::Delta::Text { text: "Hi".into() }),
            Err(DeltaError::NoBlock { .. })
        ));
    }

    /// [`Prompt::resume`] builds the request that was accepted live
    /// (2026-12-23): the paused blocks in one assistant turn, and the token.
    #[test]
    fn resume_continues_and_then_stops() {
        let read = |json: &str| -> crate::response::Message {
            serde_json::from_str(json).unwrap()
        };
        let paused = read(include_str!(
            "../test/data/resumption/pause_turn.response.json"
        ));
        let done = read(include_str!(
            "../test/data/resumption/resumed.response.json"
        ));

        let mut prompt = Prompt::user("Fetch these.").resumable();
        assert_eq!(
            serde_json::to_value(&prompt).unwrap()["resumption"],
            serde_json::json!({"type": "enabled"})
        );
        assert!(prompt.resume(&paused).unwrap());
        assert_eq!(prompt.messages.len(), 2);
        assert_eq!(prompt.messages[1].content, paused.inner.content);
        assert_eq!(
            serde_json::to_value(&prompt).unwrap()["resumption"],
            serde_json::json!({"type": "enabled", "token": "TOKEN"})
        );

        // Paused again: the same turn grows.
        assert!(prompt.resume(&paused).unwrap());
        assert_eq!(prompt.messages.len(), 2);
        assert_eq!(
            prompt.messages[1].content.len(),
            2 * paused.inner.content.len()
        );

        // Over: the token goes, the option stays, nothing is seated.
        let before = prompt.messages.clone();
        assert!(!prompt.resume(&done).unwrap());
        assert_eq!(prompt.messages, before);
        assert_eq!(prompt.resumption, Some(Resumption::enabled()));
        assert_eq!(prompt.seat(done).unwrap(), Seated::Merged);

        // No complete block: only the token is new.
        let mut empty = paused;
        empty.inner.content.0.clear();
        let mut prompt = Prompt::user("Go.").resumable();
        assert!(prompt.resume(&empty).unwrap());
        assert_eq!(prompt.messages.len(), 1);
    }

    /// The stream of a resumed turn goes through `with_message`, then
    /// `resume` or `seat`: applied to the prompt it is refused, rather than
    /// pushed as a second assistant turn.
    #[test]
    fn a_resumed_turn_is_not_streamed_onto_the_prompt() {
        let jsonl =
            include_str!("../test/data/resumption/pause_turn.sse.stream.jsonl");
        let paused = crate::stream::tests::assembled(jsonl);
        let mut prompt = Prompt::user("Fetch these.").resumable();
        assert!(prompt.resume(&paused).unwrap());

        let mut events =
            crate::utils::roundtrip_sse(jsonl).into_events().into_iter();
        let start = events.next().unwrap();
        assert!(matches!(start, stream::Event::MessageStart { .. }));
        let before = prompt.messages.clone();
        assert!(matches!(
            prompt.handle_stream_event(start),
            Err(ApplyEventError::ResumedTurn { .. })
        ));
        assert_eq!(prompt.messages, before);

        // Paused again, assembled: the one assistant turn grows.
        assert!(prompt.resume(&paused).unwrap());
        assert_eq!(prompt.messages.len(), 2);
    }

    /// Only the container's id may change on a resuming request, so the
    /// skills stay as they were asked for: not at the versions they resolved
    /// to, and not gone.
    #[test]
    fn resume_keeps_the_requested_skills() {
        let mut paused: crate::response::Message = serde_json::from_str(
            include_str!("../test/data/resumption/pause_turn.response.json"),
        )
        .unwrap();
        let ran: crate::response::Message = serde_json::from_str(include_str!(
            "../test/data/fields/container_skills.response.json"
        ))
        .unwrap();
        paused.container = ran.container;
        let id = paused.container.as_ref().unwrap().id.clone();

        let mut prompt = Prompt::user("Make a sheet.")
            .container(Skill::anthropic("xlsx"))
            .resumable();
        assert!(prompt.resume(&paused).unwrap());
        assert_eq!(
            prompt.container,
            Some(Container::new(id).add_skill(Skill::anthropic("xlsx")))
        );
    }

    #[test]
    fn debug_hides_the_resumption_token() {
        let prompt =
            Prompt::user("Hi.").resumption(ResumptionToken::from("c2VjcmV0"));
        let debug = format!("{prompt:?}");
        assert!(!debug.contains("c2VjcmV0"), "{debug}");
        assert!(debug.contains("<8 bytes>"), "{debug}");
    }

    /// The model that continues a paused turn can decline it: what it left
    /// seated goes too, or is reported if nothing takes it out.
    #[test]
    fn seat_drops_what_a_declining_model_left_in_a_paused_turn() {
        let turn = |content: &str| -> AssistantMessage {
            let content = format!(r#"{{"role":"assistant",{content}}}"#);
            serde_json::from_str(&content).unwrap()
        };
        let paused = turn(
            r#""content":[
                {"type":"thinking","thinking":"A","signature":"sigA"},
                {"type":"text","text":"Searching."},
                {"type":"server_tool_use","id":"srv1","name":"web_search",
                 "input":{}}]"#,
        );
        let fell_back = turn(
            r#""content":[
                {"type":"fallback","from":{"model":"claude-opus-5-6"},
                 "to":{"model":"claude-opus-5"},
                 "trigger":{"type":"refusal","category":"cyber"}},
                {"type":"thinking","thinking":"B","signature":"sigB"},
                {"type":"text","text":"answer"}]"#,
        );

        let mut prompt = Prompt::user("q");
        prompt.seat(paused.clone()).unwrap();
        let merged = prompt.seat(fell_back.clone()).unwrap();
        assert_eq!(merged, Seated::Merged);
        let blocks = &prompt.messages[1].content;
        assert_eq!(
            blocks
                .iter()
                .map(message::BlockKind::from)
                .collect::<Vec<_>>(),
            [
                message::BlockKind::Text,
                message::BlockKind::Fallback,
                message::BlockKind::Thought,
                message::BlockKind::Text,
            ]
        );
        prompt.push_message((Role::User, "next")).unwrap();

        // Pushed as they are, nothing takes the call out: it is reported
        // here, not by the API. A resumable prompt keeps it, and may.
        let mut whole = paused;
        whole.content.extend(fell_back.content);
        for resumable in [false, true] {
            let mut prompt = Prompt::user("q");
            if resumable {
                prompt = prompt.resumable();
            }
            prompt.push_message(whole.clone()).unwrap();
            let next = prompt.push_message((Role::User, "next"));
            match next.map(drop) {
                Ok(()) => assert!(resumable),
                Err(error) => {
                    assert!(!resumable);
                    assert!(matches!(
                        error,
                        TurnOrderError::UnfinishedServerToolUse { unfinished, .. }
                            if unfinished == ["srv1"]
                    ));
                }
            }
        }
    }

    /// A turn that fell back midway through a stream, seated by the docs'
    /// "Send the turn back" table, and whole when it is resumable.
    #[test]
    fn seat_drops_what_a_declining_model_left() {
        use message::Block;

        let call = |id: &'static str| {
            tool::Use::new("f", serde_json::json!({})).with_id(id)
        };
        let fallback = Block::Fallback {
            from: FallbackInfo::new(crate::Id::Opus56),
            to: FallbackInfo::new(crate::Id::Opus5),
            trigger: FallbackTrigger::Refusal { category: None },
        };
        let thought = Block::Thought {
            thought: "hm".into(),
            signature: "sig".into(),
        };
        let result = Block::WebFetchToolResult {
            tool_use_id: "srv_done".into(),
            content: serde_json::from_str(
                r#"{"type":"web_fetch_tool_result_error",
                    "error_code":"unavailable"}"#,
            )
            .unwrap(),
            caller: None,
            cache_control: None,
        };
        let done = Block::ServerToolUse {
            call: call("srv_done"),
        };
        let open = Block::ServerToolUse {
            call: call("srv_open"),
        };
        let turn: Content = [
            thought.clone(),
            Block::from("One."),
            done.clone(),
            result.clone(),
            call("skipped").into(),
            open,
            fallback.clone(),
            thought.clone(),
            call("live").into(),
        ]
        .into_iter()
        .collect();
        // Only the answering model's calls are there to run.
        let ids: Vec<_> = turn.tool_uses().map(|c| c.id.as_ref()).collect();
        assert_eq!(ids, ["live"]);

        let answer = || -> Message {
            let result = tool::Result::new("live", "ok");
            (message::Role::User, [Block::from(result)]).into()
        };
        let turn: Message = (message::Role::Assistant, turn).into();

        let mut prompt = Prompt::user("Go.");
        prompt.seat(turn.clone()).unwrap();
        assert_eq!(
            prompt.messages[1].content.0,
            [
                Block::from("One."),
                done,
                result,
                fallback,
                thought,
                call("live").into()
            ]
        );
        prompt.seat(answer()).unwrap();

        let mut prompt = Prompt::user("Go.").resumable();
        prompt.seat(turn.clone()).unwrap();
        assert_eq!(prompt.messages[1], turn);
        prompt.seat(answer()).unwrap();
    }

    /// The reply to a turn whose server tool waits has its results in the
    /// blocks after `message_start`: streamed, it is taken as it is whole.
    #[tokio::test]
    async fn a_streamed_reply_to_a_waiting_call_is_applied() {
        use crate::stream::Stream;

        let asked: Prompt = serde_json::from_str(include_str!(
            "../test/data/requests/waiting_answered.json"
        ))
        .unwrap();
        asked.check_turn_order().unwrap();
        let jsonl =
            include_str!("../test/data/waiting/answered.sse.stream.jsonl");

        let mut prompt = asked.clone();
        prompt.extend(Stream::replay(jsonl)).await.unwrap();
        let whole = crate::stream::tests::assembled(jsonl);
        assert_eq!(prompt.messages.len(), asked.messages.len() + 1);
        assert_eq!(
            prompt.messages.last().unwrap().content,
            whole.inner.content
        );
        prompt.check_turn_order().unwrap();

        // Cut off anywhere, `message_stop` has no say, but the stream has.
        let lines: Vec<_> = jsonl.lines().collect();
        for n in [1, lines.len() / 2, lines.len() - 1] {
            let cut = lines[..n].join("\n");
            let mut prompt = asked.clone();
            assert!(matches!(
                prompt.extend(Stream::replay(&cut)).await.unwrap_err(),
                ExtendError::Stream(crate::stream::Error::Unfinished)
            ));
        }

        // One that ends without them is refused, as it is whole.
        let mut prompt = asked;
        for json in [MESSAGE_START, TEXT_START, TEXT_DELTA, BLOCK_STOP] {
            prompt.handle_stream_event(event(json)).unwrap();
        }
        assert!(matches!(
            prompt.handle_stream_event(event(r#"{"type":"message_stop"}"#)),
            Err(ApplyEventError::TurnOrderError {
                error: TurnOrderError::UnfinishedServerToolUse { .. }
            })
        ));
    }

    #[test]
    fn push_examples_leaves_the_prompt_alone_on_error() {
        #[derive(serde::Serialize, schemars::JsonSchema)]
        struct Verdict {
            good: bool,
        }

        // The example's user turn can't follow the prompt's own.
        let prompt = Prompt::user("Hi").json_schema(json!({"mine": 1}));
        let mut pushed = prompt.clone();
        pushed
            .push_examples([("Good?", Verdict { good: true })])
            .unwrap_err();
        assert_eq!(pushed, prompt);
    }

    /// Messages that take no marker leave it to the system prompt, or the
    /// tools: it isn't dropped.
    #[test]
    fn cache_falls_back_from_a_directive() {
        let effort = || SystemMessage::effort(Effort::Low);
        let system = Prompt::default()
            .system("<a long manual>")
            .add_message(effort())
            .unwrap()
            .cache();
        assert!(system.system.as_ref().unwrap()[0].is_cached());
        system.prewarm().unwrap();

        let tools = Prompt::default()
            .add_tool(crate::tool::CustomMethodDef::simple("a", "Tool A."))
            .add_message(effort())
            .unwrap()
            .cache_1h()
            .unwrap();
        assert!(tools.tools.as_ref().unwrap()[0].is_cached());
    }
}
