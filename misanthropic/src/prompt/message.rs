//! A [`prompt::Message`] and associated types. The API will return a
//! [`response::Message`] with the same type plus additional metadata.
//!
//! [`response::Message`]: crate::response::Message
//! [`prompt::Message`]: crate::prompt::Message

use std::borrow::Cow;

use base64::engine::{Engine as _, general_purpose};
use serde::{Deserialize, Serialize};

pub use super::browser_state::{BrowserChange, BrowserState, BrowserTab};

use crate::{
    FileId,
    prompt::{Citation, Effort},
    response::{self, UnknownBlock, UnknownError, unknown::tagged_or_other},
    stream::{ContentMismatch, Delta, DeltaError},
    tool,
    utils::cold_path,
};

/// Role of the [`Message`] author.
#[derive(
    Clone,
    Copy,
    Debug,
    Serialize,
    Deserialize,
    PartialEq,
    Hash,
    derive_more::IsVariant,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Role {
    /// From the user.
    User,
    /// From the AI.
    Assistant,
    /// An operator-authoritative instruction injected *within* the
    /// conversation, distinct from the top-level [`Prompt::system`] field.
    ///
    /// Unlike a [`User`] turn, a system turn is treated as authoritative: when
    /// instructions conflict, system outranks user. It also overrides the
    /// top-level system prompt for the turns that follow it, and — appended
    /// after the cached prefix — does not bust the prompt cache.
    ///
    /// Placement is constrained; see [turn order]. Available from [Opus
    /// 4.8](crate::model::Id::Opus48) on, but not on every later model: Sonnet
    /// 5 answers as if the turn weren't there. [`Model::supports_system_role`]
    /// knows the models seen to honor one. A [`SystemMessage`] can also last
    /// for one turn only ([`clear_at`]) or change the effort level
    /// ([`effort`]). See [mid-conversation system messages].
    ///
    /// Never place untrusted content (raw tool output, retrieved documents,
    /// web content) in a system turn — keep it in [`tool::Result`] blocks.
    ///
    /// [`User`]: Role::User
    /// [`Model::supports_system_role`]: crate::model::Model::supports_system_role
    /// [`Prompt::system`]: crate::Prompt::system
    /// [`tool::Result`]: crate::tool::Result
    /// [turn order]: crate::prompt::TurnOrderError
    /// [`clear_at`]: SystemMessage::clear_at
    /// [`effort`]: SystemMessage::effort
    /// [mid-conversation system messages]: <https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages>
    System,
}

impl Role {
    /// Get the string representation of the role.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::User => "User",
            Self::Assistant => "Assistant",
            Self::System => "System",
        }
    }

    /// Convenience method for lowercase role.
    pub const fn as_lowercase(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
        }
    }

    /// Toggle the role between [`Role::User`] and [`Role::Assistant`].
    ///
    /// [`Role::System`] is not part of the user/assistant alternation, so it
    /// toggles to itself.
    pub const fn toggle(&self) -> Self {
        match self {
            Self::User => Self::Assistant,
            Self::Assistant => Self::User,
            Self::System => Self::System,
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl markers::RoleTag for Role {
    fn role(&self) -> Role {
        *self
    }
}

/// Zero-sized role markers pinning a [`RoleMessage`]'s [`Role`] at compile
/// time, plus the [`RoleTag`](markers::RoleTag) trait they share with [`Role`]
/// itself.
pub mod markers {
    use super::Role;

    /// Types usable in the `role` slot of a [`RoleMessage`]: a marker ZST
    /// fixing the role at compile time ([`User`], [`Assistant`], [`System`])
    /// or [`Role`] itself for a runtime role ([`Message`]).
    ///
    /// [`RoleMessage`]: super::RoleMessage
    /// [`Message`]: super::Message
    pub trait RoleTag: Copy {
        /// The [`Role`] this tag denotes.
        fn role(&self) -> Role;
    }

    macro_rules! marker {
        ($(#[$meta:meta])* $name:ident, $str:literal) => {
            $(#[$meta])*
            #[derive(
                Clone, Copy, Debug, Default, PartialEq, Eq, Hash,
            )]
            pub struct $name;

            impl RoleTag for $name {
                fn role(&self) -> Role {
                    Role::$name
                }
            }

            impl From<$name> for Role {
                fn from(_: $name) -> Role {
                    Role::$name
                }
            }

            impl std::fmt::Display for $name {
                fn fmt(
                    &self,
                    f: &mut std::fmt::Formatter,
                ) -> std::fmt::Result {
                    f.write_str(Role::$name.as_str())
                }
            }

            impl serde::Serialize for $name {
                fn serialize<S>(
                    &self,
                    serializer: S,
                ) -> Result<S::Ok, S::Error>
                where
                    S: serde::Serializer,
                {
                    serializer.serialize_str($str)
                }
            }

            impl<'de> serde::Deserialize<'de> for $name {
                fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
                where
                    D: serde::Deserializer<'de>,
                {
                    let role = Role::deserialize(deserializer)?;
                    if role == Role::$name {
                        Ok($name)
                    } else {
                        Err(serde::de::Error::invalid_value(
                            serde::de::Unexpected::Str(role.as_lowercase()),
                            &$str,
                        ))
                    }
                }
            }

            /// The one role string this marker (de)serializes as.
            #[cfg(feature = "json-schema")]
            impl schemars::JsonSchema for $name {
                fn inline_schema() -> bool {
                    true
                }

                fn schema_name() -> std::borrow::Cow<'static, str> {
                    stringify!($name).into()
                }

                fn json_schema(
                    _: &mut schemars::SchemaGenerator,
                ) -> schemars::Schema {
                    crate::json_schema::const_str($str)
                }
            }
        };
    }

    marker!(
        /// Marker for [`Role::User`]. See [`UserMessage`](super::UserMessage).
        User,
        "user"
    );
    marker!(
        /// Marker for [`Role::Assistant`]. See
        /// [`AssistantMessage`](super::AssistantMessage).
        Assistant,
        "assistant"
    );
    marker!(
        /// Marker for [`Role::System`]. See
        /// [`SystemMessage`](super::SystemMessage).
        System,
        "system"
    );
}

/// A message in a [`Request`], generic over how its role is known. See
/// [`response::Message`] for the version with additional metadata.
///
/// The `role` slot holds any [`RoleTag`](markers::RoleTag): [`Role`] for a
/// runtime role ([`Message`]) or a [`markers`] ZST fixing it at compile time
/// ([`UserMessage`], [`AssistantMessage`], [`SystemMessage`]). Derefs to
/// [`Content`] (and through it to `Vec<Block>`), so content accessors and
/// mutators like [`Content::cache`] apply directly — mutating content can
/// never change the role.
///
/// A message is [`Display`]ed as markdown with a heading indicating the
/// [`Role`] of the author. [`Image`]s are supported and will be rendered as
/// markdown images with embedded base64 data.
///
/// [`Display`]: std::fmt::Display
/// [`Request`]: crate::prompt
/// [`response::Message`]: crate::response::Message
#[derive(
    Debug,
    Serialize,
    Deserialize,
    Clone,
    derive_more::Deref,
    derive_more::DerefMut,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "{R}Message"))]
#[non_exhaustive]
pub struct RoleMessage<R> {
    /// Who is the message from.
    pub role: R,
    /// The [`Content`] of the message as a sequence of [`Block`]s.
    #[deref]
    #[deref_mut]
    pub content: Content,
    /// How long the model sees this message. Only a [`System`](Role::System)
    /// message takes it — see [`SystemMessage::clear_at`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_at: Option<ClearAt>,
    /// Output settings from this point on. Only a [`System`](Role::System)
    /// message takes them — see [`SystemMessage::effort`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_config: Option<MessageOutputConfig>,
}

/// A message whose [`Role`] is only known at runtime.
pub type Message = RoleMessage<Role>;

/// A message guaranteed to be from the user.
pub type UserMessage = RoleMessage<markers::User>;

/// A message guaranteed to be from the assistant.
pub type AssistantMessage = RoleMessage<markers::Assistant>;

/// A message guaranteed to be a mid-conversation system turn. See
/// [`Role::System`] for semantics and placement rules.
///
/// Three extras go with the role, each behind a [`Beta`](crate::Beta) flag:
/// [`clear_at`](SystemMessage::clear_at), [`effort`](SystemMessage::effort)
/// and tool changes ([`add_tool`](SystemMessage::add_tool),
/// [`remove_tool`](SystemMessage::remove_tool)).
///
/// ```
/// use misanthropic::{
///     Prompt,
///     prompt::{Effort, SystemMessage, message::{ClearAt, Role}},
/// };
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let prompt = Prompt::user("Draft a status update on the migration.")
///     // Seen for this turn only, then costs nothing.
///     .add_message(
///         SystemMessage::from("The reader is on call: under 50 words.")
///             .clear_at(ClearAt::NextUserMessage),
///     )?
///     .add_message((Role::Assistant, "Migration done; no action needed."))?
///     // From the next user turn on, spend less.
///     .add_message(SystemMessage::effort(Effort::Low))?
///     .add_message((Role::User, "Thanks. Now one for the changelog."))?;
/// # assert_eq!(prompt.messages.len(), 5);
/// # Ok(())
/// # }
/// ```
pub type SystemMessage = RoleMessage<markers::System>;

/// How long a [`SystemMessage`] stays in front of the model, set with
/// [`SystemMessage::clear_at`].
#[derive(
    Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ClearAt {
    /// On every request that includes it. The API default.
    #[default]
    Never,
    /// Until a later [`User`](Role::User) message exists (one of only
    /// [`tool::Result`]s counts): a [turn-scoped] message. Then it stays in
    /// the history at no token cost.
    ///
    /// [turn-scoped]: <https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages#turn-scoped-system-messages>
    NextUserMessage,
}

/// Output settings a [`SystemMessage`] changes partway through a
/// conversation: [`OutputConfig`]'s per-message counterpart, which takes only
/// the effort. Needs [`Beta::MidConversationOutputConfig`].
///
/// [`OutputConfig`]: crate::prompt::OutputConfig
/// [`Beta::MidConversationOutputConfig`]: crate::Beta::MidConversationOutputConfig
#[derive(
    Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MessageOutputConfig {
    /// The new [`Effort`] level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

impl From<Effort> for MessageOutputConfig {
    fn from(effort: Effort) -> Self {
        Self {
            effort: Some(effort),
        }
    }
}

impl SystemMessage {
    /// A message with no content that sets a new [`Effort`] level for the
    /// turns after it, keeping the cached prefix that changing
    /// [`Prompt::effort`] would lose. The level starts at the next user turn
    /// with new input, or at the reply when it directly follows such a turn.
    ///
    /// The API takes it at any position (see [turn order]). Needs
    /// [`Beta::MidConversationOutputConfig`]. See [per-message effort].
    ///
    /// [`Prompt::effort`]: crate::Prompt::effort
    /// [turn order]: crate::prompt::TurnOrderError
    /// [`Beta::MidConversationOutputConfig`]: crate::Beta::MidConversationOutputConfig
    /// [per-message effort]: <https://platform.claude.com/docs/en/build-with-claude/effort-per-message>
    pub fn effort(effort: Effort) -> Self {
        Self::from(Content(vec![])).with_effort(effort)
    }

    /// Set a new [`Effort`] level along with the content — see
    /// [`Self::effort`]. The API rejects it on a message that
    /// [clears](Self::clear_at).
    pub fn with_effort(mut self, effort: Effort) -> Self {
        self.output_config = Some(effort.into());
        self
    }

    /// Set how long the model sees this message, e.g. a reminder for one
    /// turn. A cleared message must stay in the history as it was sent, takes
    /// only text, and takes no [`cache_control`](CacheControl). Needs
    /// [`Beta::MidConversationSystemClearAt`]. See [turn-scoped messages].
    ///
    /// [`Beta::MidConversationSystemClearAt`]: crate::Beta::MidConversationSystemClearAt
    /// [turn-scoped messages]: <https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages#turn-scoped-system-messages>
    pub fn clear_at(mut self, clear_at: ClearAt) -> Self {
        self.clear_at = Some(clear_at);
        self
    }
}

#[cfg(not(feature = "markdown"))]
impl<R> std::fmt::Display for RoleMessage<R>
where
    R: markers::RoleTag,
{
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{}{}{}{}",
            Self::HEADING,
            self.role.role(),
            Content::SEP,
            self.content
        )
    }
}

impl<R> RoleMessage<R> {
    /// Heading for the message when rendered as markdown using [`Display`].
    ///
    /// [`Display`]: std::fmt::Display
    pub const HEADING: &'static str = "### ";

    /// A message of `content` from `role`.
    pub fn new(role: R, content: impl Into<Content>) -> Self {
        Self {
            role,
            content: content.into(),
            clear_at: None,
            output_config: None,
        }
    }

    /// Whether this message is [`ClearAt::NextUserMessage`]: shown to the
    /// model for one turn.
    pub fn is_turn_scoped(&self) -> bool {
        self.clear_at == Some(ClearAt::NextUserMessage)
    }

    /// Returns Some([`tool::Use`]) if the final [`Content`] [`Block`] is a
    /// [`Block::ToolUse`].
    pub fn tool_use(&self) -> Option<&crate::tool::Use> {
        self.content.last()?.tool_use()
    }

    /// Returns Some([`tool::Use`]) if the final [`Content`] [`Block`] is a
    /// [`Block::ServerToolUse`] (a server tool the API ran itself).
    pub fn server_tool_use(&self) -> Option<&crate::tool::Use> {
        match self.content.last()? {
            Block::ServerToolUse { call } => Some(call),
            _ => None,
        }
    }

    /// Returns Some([`tool::Result`]) if the first [`Content`] [`Block`] is a
    /// [`Block::ToolResult`].
    pub fn tool_result(&self) -> Option<&crate::tool::Result> {
        if let Some(Block::ToolResult { result }) = self.content.first() {
            Some(result)
        } else {
            None
        }
    }

    /// Whether any [`Content`] [`Block`] is a call the API runs (see
    /// [`Block::server_side_use`]).
    fn has_server_tool_use(&self) -> bool {
        self.content.iter().any(|b| b.server_side_use().is_some())
    }

    /// Ids of this turn's in-flight [`ServerToolUse`](Block::ServerToolUse)
    /// and [`McpToolUse`](Block::McpToolUse) calls: answered by no
    /// server-tool result in the turn, and not waiting
    /// on a client [`ToolUse`](Block::ToolUse) they made ([programmatic tool
    /// calling], by its [`caller`](crate::tool::Use::caller)). Non-empty on a
    /// paused turn — which only an assistant continuation may follow (see
    /// [`Message::may_precede`]).
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    pub fn unfinished_server_tool_uses(&self) -> impl Iterator<Item = &str> {
        // The API skips the calls of a model that declined.
        self.without_result(self.content.after_fallback())
    }

    /// Ids of the [`ServerToolUse`](Block::ServerToolUse) calls in `blocks`,
    /// some of this turn's, that are answered by nothing in the turn and
    /// wait on no client call they made.
    fn without_result<'a>(
        &'a self,
        blocks: &'a [Block],
    ) -> impl Iterator<Item = &'a str> {
        let settled: std::collections::BTreeSet<&str> = self
            .content
            .iter()
            .filter_map(|block| {
                block
                    .server_tool_result_id()
                    .or_else(|| block.tool_use()?.caller.as_ref()?.tool_id())
            })
            .collect();
        // `blocks` ends the content.
        let start = self.content.len() - blocks.len();
        blocks
            .iter()
            .enumerate()
            .filter_map(move |(i, block)| {
                Some((start + i, block.server_side_use()?.id.as_ref()))
            })
            // In range: `i` is a block's own index, so `i + 1` is at most
            // the length.
            .filter(move |(i, id)| {
                !settled.contains(id)
                    && !answered_by_unknown(&self.content[i + 1..], id)
            })
            .map(|(_, id)| id)
    }

    /// Whether the final [`Content`] [`Block`] is a server-tool *result* —
    /// the one assistant tail the API allows a [`System`](Role::System) turn
    /// to follow (the turn-order rule behind
    /// [`TurnOrderError`](crate::prompt::TurnOrderError)). Strict on the
    /// *last* block by design — the validator's own words: "role 'system'
    /// must follow a 'user' message or an 'assistant' message ending in a
    /// server tool result" (verified live, 2026-06-12; the docs' "ending in
    /// server tool use" is wrong on the wire).
    pub fn ends_in_server_tool_result(&self) -> bool {
        self.content
            .last()
            .is_some_and(Block::is_server_tool_result)
    }
}

impl<R> RoleMessage<R>
where
    R: markers::RoleTag,
{
    /// A turn whose [`Content`] is a single [`Block::Text`]. Handy for
    /// prefill and for hand-authored examples (see
    /// [`Prompt::add_examples`](crate::Prompt::add_examples)).
    pub fn text<T>(text: T) -> Self
    where
        T: Into<crate::Text>,
        R: Default,
    {
        Content::text(text).into()
    }

    /// Whether this is a [`System`](Role::System) message with no content
    /// that only changes settings ([`SystemMessage::effort`]). The API takes
    /// one at any position, so [turn order](crate::prompt::TurnOrderError)
    /// looks through it.
    pub fn is_directive(&self) -> bool {
        self.role.role().is_system()
            && self.content.is_empty()
            && self
                .output_config
                .as_ref()
                .is_some_and(|config| config.effort.is_some())
    }

    /// Whether `next`'s content can join this message: both are
    /// [`System`](Role::System) turns that last as long, and neither changes
    /// the effort.
    pub(crate) fn absorbs(&self, next: &SystemMessage) -> bool {
        self.role.role().is_system()
            && self.is_turn_scoped() == next.is_turn_scoped()
            && self.output_config.is_none()
            && next.output_config.is_none()
    }

    /// A convenience method to fix an incomplete [`Block::Thought`] in the case
    /// of interruption in a streaming context.
    ///
    /// Such messages must be removed or the API will reject the request if this
    /// is sent in a new request (because the signature will be absent).
    ///
    /// If, after removing the last block, there are no more blocks, None will
    /// be returned.
    pub fn remove_incomplete_thought(mut self) -> Option<Self> {
        if self.role.role() != Role::Assistant {
            // There cannot be thinking content from the user.
            return Some(self);
        }

        if let Some(Block::Thought { signature, .. }) = self.content.last()
            && signature.is_empty()
        {
            self.content.pop();
        }

        if self.is_empty() { None } else { Some(self) }
    }
}

impl Message {
    /// Validate that this turn may be immediately followed by `next` in the
    /// `messages` array, returning the specific [`TurnOrderError`] on the
    /// first violation. (There is no `bool` coercion in Rust — call
    /// [`is_ok`](Result::is_ok) for a predicate, or `?` to propagate.)
    ///
    /// A [directive](Self::is_directive) may stand anywhere, so either side
    /// being one is `Ok`: what it stands between is for
    /// [`Prompt::check_turn_order`](crate::Prompt::check_turn_order), which
    /// looks through it.
    ///
    /// Enforces:
    ///
    /// - neither turn holds an unknown block that was streamed in pieces, an
    ///   [`Unassembled`] otherwise.
    /// - the user/assistant role alternation plus the mid-conversation
    ///   [`System`](Role::System) placement rules, with content-sensitive
    ///   exceptions on an [`Assistant`](Role::Assistant) tail — a
    ///   [`BadTransition`] otherwise:
    ///   - two adjacent `Assistant` turns when the first carries a
    ///     [`ServerToolUse`](Block::ServerToolUse) or
    ///     [`McpToolUse`](Block::McpToolUse) block (a paused turn and its
    ///     continuation);
    ///   - `Assistant` → `System` when the first
    ///     [ends in a server-tool *result*](Self::ends_in_server_tool_result).
    ///     This is the **wire** rule, verified live against the validator
    ///     (2026-06-12, pinned by the `count_tokens` placement probes): the
    ///     docs' "ending in server tool use" is wrong, so a *paused* turn
    ///     (ending in the in-flight use) is **not** a legal predecessor.
    ///   - a [`Compaction`](Block::Compaction) block: `Assistant` →
    ///     `Assistant` when the first ends in one, and `Assistant` →
    ///     `System` when the first is nothing else (`[text, compaction]` →
    ///     `system` is a 400; probed on `count_tokens`, 2026-12-23).
    /// - only an `Assistant` continuation may follow a turn with a server
    ///   tool [still in flight](Self::unfinished_server_tool_uses) — an
    ///   [`UnfinishedServerToolUse`] otherwise. A `server_tool_use` or
    ///   `mcp_tool_use` left without its result 400s once any other turn
    ///   follows, with one exception (both verified live): the model called
    ///   client tools beside it, and `next` is their results and [nothing
    ///   else]. The API then runs the [waiting] call, and the next assistant
    ///   turn has its result
    ///   ([`check_turn_order`](crate::Prompt::check_turn_order) sees to it).
    ///   A programmatic call awaiting client results is not in flight. One that a model made before it
    ///   [declined](Block::Fallback) counts too: take it out with
    ///   [`Content::drop_declined`], unless the prompt is
    ///   [`resumable`](crate::Prompt::resumable), whose
    ///   [`check_turn_order`](crate::Prompt::check_turn_order) allows it.
    /// - every client [`ToolUse`](Block::ToolUse) in this turn is answered by
    ///   a matching leading [`ToolResult`](Block::ToolResult) in `next` — an
    ///   [`UnansweredToolUse`] otherwise (#102). A
    ///   [`running`](tool::Result::running) one answers it.
    /// - no [tool change](Block::ToolAddition) right after an `Assistant`
    ///   turn ending in a server-tool result — a [`ToolChangeAfterPause`]
    ///   otherwise. Nor with only `System` turns between, which
    ///   [`check_turn_order`](crate::Prompt::check_turn_order) sees.
    ///
    /// The within-message "results lead" rule is *not* pairwise and is checked
    /// per message by [`Prompt::check_turn_order`](crate::Prompt::check_turn_order).
    ///
    /// [waiting]: <https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons#when-a-server-tool-is-still-waiting>
    /// [nothing else]: Block::ToolResult
    /// [`TurnOrderError`]: crate::prompt::TurnOrderError
    /// [`BadTransition`]: crate::prompt::TurnOrderError::BadTransition
    /// [`Unassembled`]: crate::prompt::TurnOrderError::Unassembled
    /// [`UnansweredToolUse`]: crate::prompt::TurnOrderError::UnansweredToolUse
    /// [`ToolChangeAfterPause`]: crate::prompt::TurnOrderError::ToolChangeAfterPause
    /// [`UnfinishedServerToolUse`]: super::TurnOrderError::UnfinishedServerToolUse
    pub fn may_precede(
        &self,
        next: &Self,
    ) -> Result<(), crate::prompt::TurnOrderError> {
        self.may_precede_if(next, false)
    }

    /// [`Self::may_precede`], in a [resumable](crate::Prompt::resumable)
    /// prompt or not: only there does the API skip the unanswered calls of a
    /// model that declined.
    pub(crate) fn may_precede_if(
        &self,
        next: &Self,
        resumable: bool,
    ) -> Result<(), crate::prompt::TurnOrderError> {
        use crate::prompt::TurnOrderError;
        use Role::{Assistant, System, User};

        self.check_assembled()?;
        next.check_assembled()?;
        if self.is_directive() || next.is_directive() {
            return Ok(());
        }

        let role_ok = matches!(
            (self.role, next.role),
            (User, Assistant)
                | (Assistant, User)
                | (User, System)
                | (System, System)
                | (System, Assistant)
        ) || (self.role == Assistant
            && next.role == Assistant
            && (self.has_server_tool_use() || self.ends_in_compaction()))
            || (self.role == Assistant
                && next.role == System
                && (self.ends_in_server_tool_result()
                    || self.is_only_compaction()));
        if !role_ok {
            return Err(TurnOrderError::BadTransition {
                first: self.clone(),
                second: next.clone(),
            });
        }

        if self.ends_in_server_tool_result() && next.changes_tools() {
            return Err(TurnOrderError::ToolChangeAfterPause {
                message: next.clone(),
            });
        }

        // An in-flight server tool admits only its continuation, or the
        // results of the client calls made beside it.
        let answers = next.role == User
            && next.has_only_tool_results()
            && self.client_tool_use_ids().next().is_some();
        if next.role != Assistant && !answers {
            let unfinished: Vec<String> =
                self.in_flight(resumable).map(String::from).collect();
            if !unfinished.is_empty() {
                return Err(TurnOrderError::UnfinishedServerToolUse {
                    message: self.clone(),
                    unfinished,
                });
            }
        }

        // Every client `tool_use` must be answered by a matching leading
        // `tool_result` in `next`. A no-op unless this turn carries client
        // tool-use blocks (so it never fires on plain turns or a
        // `server_tool_use` tail — the API answers those itself).
        let answered: std::collections::BTreeSet<&str> =
            next.leading_tool_result_ids().collect();
        let unanswered: Vec<String> = self
            .client_tool_use_ids()
            .filter(|id| !answered.contains(id))
            .map(String::from)
            .collect();
        if !unanswered.is_empty() {
            return Err(TurnOrderError::UnansweredToolUse {
                message: self.clone(),
                unanswered,
            });
        }

        Ok(())
    }

    /// [`Self::unfinished_server_tool_uses`], in a
    /// [resumable](crate::Prompt::resumable) prompt or not: there the API
    /// skips those of a model that declined.
    pub(crate) fn in_flight(
        &self,
        resumable: bool,
    ) -> impl Iterator<Item = &str> {
        self.without_result(match resumable {
            true => self.content.after_fallback(),
            false => &self.content,
        })
    }

    /// Add a whole `call`, one of the three kinds of tool use, unless it is
    /// here already.
    pub(crate) fn push_call(&mut self, call: Block) {
        fn id(block: &Block) -> Option<&str> {
            let call = block.tool_use().or(block.server_side_use())?;
            Some(&call.id)
        }
        if !self.content.iter().any(|block| id(block) == id(&call)) {
            self.content.push(call);
        }
    }

    /// Whether this holds [`ToolResult`](Block::ToolResult)s and nothing else.
    pub(crate) fn has_only_tool_results(&self) -> bool {
        !self.content.is_empty()
            && self.content.iter().all(Block::is_tool_result)
    }

    /// Whether this offers or withdraws a tool.
    pub(crate) fn changes_tools(&self) -> bool {
        self.content.iter().any(Block::is_tool_change)
    }

    /// An error if the turn holds an unknown block in pieces, here or in a
    /// tool result: see [`TurnOrderError::Unassembled`].
    ///
    /// [`TurnOrderError::Unassembled`]: crate::prompt::TurnOrderError::Unassembled
    pub(crate) fn check_assembled(
        &self,
    ) -> Result<(), crate::prompt::TurnOrderError> {
        let block = self.content.unknown_blocks();
        match block.into_iter().find(|block| block.is_unassembled()) {
            Some(block) => Err(crate::prompt::TurnOrderError::Unassembled {
                message: self.clone(),
                kind: block.kind().to_owned(),
            }),
            None => Ok(()),
        }
    }

    /// An error if the turn is nested too deep to be loaded again: see
    /// [`TurnOrderError::TooDeep`].
    ///
    /// [`TurnOrderError::TooDeep`]: crate::prompt::TurnOrderError::TooDeep
    pub(crate) fn check_depth(
        &self,
    ) -> Result<(), crate::prompt::TurnOrderError> {
        let depth = crate::utils::json_depth(self);
        match depth > crate::utils::MAX_DEPTH {
            true => Err(crate::prompt::TurnOrderError::TooDeep {
                message: self.clone(),
                depth,
            }),
            false => Ok(()),
        }
    }

    /// Whether this turn may be the first: a user turn, or an assistant turn
    /// whose [`Compaction`](Block::Compaction) block stands in for the
    /// messages before it.
    pub(crate) fn may_open(&self) -> bool {
        match self.role {
            Role::User => true,
            Role::Assistant => self.content.iter().any(Block::is_compaction),
            Role::System => false,
        }
    }

    /// Whether the last block is a [`Compaction`](Block::Compaction), so
    /// that the reply to it is still to come.
    fn ends_in_compaction(&self) -> bool {
        self.content.last().is_some_and(Block::is_compaction)
    }

    /// Whether this is a turn paused after a [`Compact`] edit's summary, so
    /// that the model is yet to answer. Not an on-demand summary, which
    /// (alone) is signed: that one opens a conversation, whose next turn is
    /// the user's.
    ///
    /// [`Compact`]: crate::prompt::Compact
    #[cfg(feature = "chat")]
    pub(crate) fn paused_on_compaction(&self) -> bool {
        matches!(
            self.content.last(),
            Some(Block::Compaction {
                signature: None,
                ..
            })
        )
    }

    /// Whether this turn is a [`Compaction`](Block::Compaction) block and
    /// nothing else.
    fn is_only_compaction(&self) -> bool {
        matches!(self.content.as_slice(), [block] if block.is_compaction())
    }

    /// Whether every [`Block::ToolResult`] in this turn *leads* — i.e. the
    /// results form a contiguous prefix, with no result after a non-result
    /// block. The wire requires `tool_result` blocks to lead their user
    /// message (`[text, tool_result]` is a 400; `[tool_result, text]` is
    /// accepted). Trivially true for content with no results.
    pub(crate) fn results_lead(&self) -> bool {
        !self
            .content
            .iter()
            .skip_while(|block| block.is_tool_result())
            .any(Block::is_tool_result)
    }

    /// Ids of the *client* [`Block::ToolUse`] calls in this turn — the ones
    /// the caller must answer with a `tool_result` in the next turn.
    /// [`ServerToolUse`](Block::ServerToolUse) and
    /// [`McpToolUse`](Block::McpToolUse) are excluded: the API answers those
    /// itself.
    pub(crate) fn client_tool_use_ids(&self) -> impl Iterator<Item = &str> {
        self.content.tool_uses().map(|call| call.id.as_ref())
    }

    /// Every client [`Block::ToolResult`]'s result in this turn.
    pub(crate) fn tool_results(&self) -> impl Iterator<Item = &tool::Result> {
        self.content.iter().filter_map(|b| match b {
            Block::ToolResult { result } => Some(result),
            _ => None,
        })
    }

    /// Ids answered by the *leading* run of [`Block::ToolResult`] blocks (the
    /// `tool_use_id` each carries). Only the leading run counts — a result
    /// that does not lead is itself a [`results_lead`](Self::results_lead)
    /// violation.
    pub(crate) fn leading_tool_result_ids(&self) -> impl Iterator<Item = &str> {
        self.content
            .iter()
            .take_while(|b| b.is_tool_result())
            .filter_map(|b| match b {
                Block::ToolResult { result } => {
                    Some(result.tool_use_id.as_ref())
                }
                _ => None,
            })
    }
}

impl<R> From<Content> for RoleMessage<R>
where
    R: Default,
{
    fn from(content: Content) -> Self {
        Self::new(R::default(), content)
    }
}

impl<R> From<String> for RoleMessage<R>
where
    R: Default,
{
    fn from(string: String) -> Self {
        Content::text(string).into()
    }
}

impl<R> From<&str> for RoleMessage<R>
where
    R: Default,
{
    fn from(string: &str) -> Self {
        Content::text(string.to_owned()).into()
    }
}

impl<R, T> FromIterator<T> for RoleMessage<R>
where
    R: Default,
    T: Into<Block>,
{
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::from(Content::from_iter(iter))
    }
}

impl<R> IntoIterator for RoleMessage<R> {
    type Item = Block;
    type IntoIter = std::vec::IntoIter<Block>;

    fn into_iter(self) -> Self::IntoIter {
        self.content.into_iter()
    }
}

/// Per-marker conversions that would conflict with blanket impls (reflexive
/// [`From`], `T: Into<Block>` into [`Content`]) if written generically.
macro_rules! marker_conversions {
    ($marker:ident) => {
        impl From<RoleMessage<markers::$marker>> for Message {
            fn from(message: RoleMessage<markers::$marker>) -> Self {
                Self {
                    role: Role::$marker,
                    content: message.content,
                    clear_at: message.clear_at,
                    output_config: message.output_config,
                }
            }
        }

        impl From<RoleMessage<markers::$marker>> for Content {
            fn from(message: RoleMessage<markers::$marker>) -> Self {
                message.content
            }
        }

        impl TryFrom<Message> for RoleMessage<markers::$marker> {
            type Error = WrongRole;

            fn try_from(message: Message) -> Result<Self, Self::Error> {
                if message.role == Role::$marker {
                    Ok(Self {
                        role: markers::$marker,
                        content: message.content,
                        clear_at: message.clear_at,
                        output_config: message.output_config,
                    })
                } else {
                    Err(WrongRole {
                        expected: Role::$marker,
                        actual: message.role,
                    })
                }
            }
        }
    };
}

marker_conversions!(User);
marker_conversions!(Assistant);
marker_conversions!(System);

/// Error converting a [`Message`] into a role-pinned [`RoleMessage`] whose
/// role doesn't match.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, thiserror::Error)]
#[error("expected a {expected} message, got {actual}")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WrongRole {
    /// The [`Role`] the target type requires.
    pub expected: Role,
    /// The [`Role`] the message actually has.
    pub actual: Role,
}

impl From<WrongRole> for Cow<'static, str> {
    fn from(err: WrongRole) -> Self {
        err.to_string().into()
    }
}

impl From<response::Message> for Message {
    fn from(message: response::Message) -> Self {
        message.inner.into()
    }
}

impl From<response::Message> for AssistantMessage {
    fn from(message: response::Message) -> Self {
        message.inner
    }
}

impl<T> From<(Role, T)> for Message
where
    T: Into<Content>,
{
    fn from((role, content): (Role, T)) -> Self {
        Self::new(role, content)
    }
}

impl From<tool::Use> for Message {
    fn from(call: tool::Use) -> Self {
        Message::new(Role::Assistant, call)
    }
}

impl From<tool::Result> for Message {
    fn from(result: tool::Result) -> Self {
        Message::new(Role::User, result)
    }
}

#[cfg(feature = "markdown")]
impl<R> crate::markdown::ToMarkdown for RoleMessage<R>
where
    R: markers::RoleTag,
{
    /// Returns an iterator over the text as [`pulldown_cmark::Event`]s using
    /// custom [`Options`]. This is [`Content`] markdown plus a heading for the
    /// [`Role`].
    ///
    /// [`Options`]: crate::markdown::Options
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        use pulldown_cmark::{Event, HeadingLevel::H3, Tag};

        let mut content =
            self.content.markdown_events_custom(options).peekable();
        let hidden = match self.content.last() {
            Some(Block::ToolResult { .. }) => !options.tool_results,
            Some(Block::ToolUse { .. }) => !options.tool_use,
            _ => false,
        };
        // A hidden call can follow text that isn't.
        if hidden && content.peek().is_none() {
            return Box::new(std::iter::empty());
        }
        let role = match self.content.last() {
            Some(Block::ToolResult { result }) if !hidden => {
                // Readable results say each one's error themselves, so a
                // message of several is not headed by its last one's
                if result.is_error() && !options.readable_tools {
                    "Error"
                } else {
                    "Tool"
                }
            }
            _ => self.role.role().as_str(),
        };
        let heading_tag = Tag::Heading {
            level: options.heading_level.unwrap_or(H3),
            id: None,
            classes: vec![],
            attrs: if options.attrs {
                vec![("role".into(), Some(role.to_lowercase().into()))]
            } else {
                vec![]
            },
        };
        let heading_end = heading_tag.to_end();
        let heading = [
            Event::Start(heading_tag),
            Event::Text(role.into()),
            Event::End(heading_end),
        ];

        let rule: Box<dyn Iterator<Item = Event<'_>>> = if options.separators {
            Box::new(std::iter::once(Event::Rule))
        } else {
            Box::new(std::iter::empty())
        };
        Box::new(rule.chain(heading).chain(content))
    }
}

#[cfg(feature = "markdown")]
impl<R> std::fmt::Display for RoleMessage<R>
where
    R: markers::RoleTag,
{
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        use crate::markdown::ToMarkdown;

        self.write_markdown(f)
    }
}

impl From<tool::Result> for UserMessage {
    fn from(result: tool::Result) -> Self {
        Content::from(result).into()
    }
}

#[cfg(feature = "dioxus")]
impl From<dioxus::events::FormEvent> for UserMessage {
    fn from(event: dioxus::events::FormEvent) -> Self {
        Content::from(event.data().value()).into()
    }
}

#[cfg(feature = "dioxus")]
impl From<dioxus::html::FormData> for UserMessage {
    fn from(data: dioxus::html::FormData) -> Self {
        Content::from(data).into()
    }
}

/// Content of a [`Message`], stored as a sequence of [`Block`]s.
///
/// [`Content`] derefs to `Vec<Block>`, so the usual slice/`Vec` accessors
/// (`get`, `get_mut`, `iter`, `iter_mut`, `len`, indexing, ...) are available
/// directly. On the wire it always serializes as an array of blocks; a bare
/// JSON string is still accepted when deserializing and becomes a single
/// [`Block::Text`].
#[derive(
    Clone, Debug, Hash, Serialize, derive_more::Deref, derive_more::DerefMut,
)]
#[serde(transparent)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
pub struct Content(pub Vec<Block>);

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        // The API's "content may be a bare string or an array of blocks",
        // normalized to blocks. By hand, as the untagged derive would lose
        // what is wrong with a block.
        let blocks = match serde_json::Value::deserialize(deserializer)? {
            text @ serde_json::Value::String(_) => {
                crate::Text::deserialize(text)
                    .map(|text| vec![Block::text(text)])
            }
            blocks => Vec::deserialize(blocks),
        };
        blocks.map(Self).map_err(D::Error::custom)
    }
}

/// Hand-written to match the asymmetric serde above: always an array of
/// [`Block`]s when serialized, but a bare string is accepted too.
#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for Content {
    fn schema_name() -> Cow<'static, str> {
        "Content".into()
    }

    fn schema_id() -> Cow<'static, str> {
        concat!(module_path!(), "::Content").into()
    }

    fn json_schema(
        generator: &mut schemars::SchemaGenerator,
    ) -> schemars::Schema {
        let blocks = generator.subschema_for::<Vec<Block>>();
        if generator.contract().is_serialize() {
            return blocks;
        }
        let text = generator.subschema_for::<String>();
        schemars::json_schema!({ "anyOf": [text, blocks] })
    }
}

impl Content {
    /// Text content as a single [`Block::Text`].
    pub fn text<T>(text: T) -> Self
    where
        T: Into<crate::Text>,
    {
        Self(vec![Block::text(text)])
    }

    /// Add a [`Block`] to the [`Content`], returning the index of the inserted
    /// block.
    pub fn push<P>(&mut self, part: P) -> usize
    where
        P: Into<Block>,
    {
        let index = self.0.len();
        self.0.push(part.into());
        index
    }

    /// Add a cache breakpoint to the final [`Block`]. Does nothing if there is
    /// none, or it takes none (see [`Block::cache_with`]).
    ///
    /// Uses the default 5-minute ephemeral TTL. For a 1-hour TTL, use
    /// [`cache_1h`](Content::cache_1h).
    pub fn cache(&mut self) -> &mut Self {
        self.cache_with(CacheControl::ephemeral())
    }

    /// Add a 1-hour cache breakpoint to the final [`Block`].
    ///
    /// Behaves identically to [`cache`](Content::cache) but uses
    /// [`CacheControl::one_hour`].
    pub fn cache_1h(&mut self) -> &mut Self {
        self.cache_with(CacheControl::one_hour())
    }

    /// Add a cache breakpoint with a caller-provided [`CacheControl`] to the
    /// final [`Block`]. Does nothing if there is none, or it takes none (see
    /// [`Block::cache_with`]).
    pub fn cache_with(&mut self, cache_control: CacheControl) -> &mut Self {
        if let Some(block) = self.0.last_mut() {
            block.cache_with(cache_control);
        }
        self
    }

    /// Remove all cache breakpoints from all blocks in this content.
    pub fn uncache(&mut self) -> &mut Self {
        for block in &mut self.0 {
            block.uncache();
        }
        self
    }

    /// Returns `true` if any block in this content has a cache breakpoint.
    pub fn has_cache(&self) -> bool {
        self.0.iter().any(|b| b.is_cached())
    }

    /// Whether a breakpoint covers the content up to where an automatic one
    /// would go: see [`auto_cache_index`](Self::auto_cache_index).
    pub(crate) fn is_cached_at_end(&self) -> bool {
        self.auto_cache_index()
            .is_some_and(|end| self.iter().skip(end).any(Block::is_cached))
    }

    /// Whether any breakpoint lasts less than an hour.
    pub(crate) fn has_short_cache(&self) -> bool {
        self.iter()
            .filter_map(Block::cache_control)
            .any(|marker| !matches!(marker.ttl(), CacheTtl::OneHour))
    }

    /// Every client [`tool::Use`] ([`Block::ToolUse`]), in order. Server tool
    /// calls ([`Block::ServerToolUse`], [`Block::McpToolUse`]) are not
    /// included — the API runs those. Nor are the calls of a model that
    /// declined (before a [`Block::Fallback`]): they are never to be run.
    /// Raw: a response's [`tool_uses`] is the stop-reason-gated view, the one
    /// to dispatch from.
    ///
    /// [`tool_uses`]: crate::response::Message::tool_uses
    pub fn tool_uses(&self) -> impl Iterator<Item = &tool::Use> {
        self.after_fallback().iter().filter_map(Block::tool_use)
    }

    /// Whether any block holds something this crate kept without
    /// understanding: see [`Block::has_unknown`] for what counts.
    pub fn has_unknown(&self) -> bool {
        self.unknown().is_some()
    }

    /// Every [`Block::Other`], here or in a tool result.
    pub(crate) fn unknown_blocks(&self) -> Vec<&UnknownBlock> {
        self.iter()
            .flat_map(|block| match block {
                Block::Other(block) => vec![block],
                Block::ToolResult { result } => result.content.unknown_blocks(),
                Block::McpToolResult {
                    content: McpToolResultContent::Blocks(content),
                    ..
                } => content.unknown_blocks(),
                _ => vec![],
            })
            .collect()
    }

    /// The first thing [`has_unknown`](Self::has_unknown) means.
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        self.iter().find_map(Block::unknown)
    }

    /// The block an automatic breakpoint meant for the end goes on: the last
    /// one, or none if it takes no marker. But an [`Other`](Block::Other)
    /// is passed over, for the nearest block before it that takes one.
    pub(crate) fn auto_cache_index(&self) -> Option<usize> {
        match self.last()? {
            Block::Other(_) => self.iter().rposition(Block::takes_auto_cache),
            last => last.takes_auto_cache().then(|| self.len() - 1),
        }
    }

    /// Index of the last [`Block::Fallback`].
    fn last_fallback(&self) -> Option<usize> {
        self.0.iter().rposition(Block::is_fallback)
    }

    /// The blocks of the model that produced the turn: those after the last
    /// [`Block::Fallback`], or all of them if there is none.
    pub fn after_fallback(&self) -> &[Block] {
        // Even an empty slice splits into one part, so there always is a last.
        self.0.rsplit(Block::is_fallback).next().unwrap_or_default()
    }

    /// Remove, and return, what a model that declined midway through a
    /// stream left before the last [`Block::Fallback`] that the API [won't
    /// take back]: its thinking, its client calls, server calls without a
    /// result, and `connector_text` (a [`Block::Other`]). Its text stays, as
    /// the next model continued from it.
    ///
    /// A cache breakpoint on one of them moves back to the nearest kept block
    /// that can hold it. With none before it, it goes with its block.
    ///
    /// [`Prompt::seat`] does this. Don't, for a [resumable] turn: that goes
    /// back whole.
    ///
    /// [won't take back]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/server-side-fallback/responses#send-the-turn-back>
    /// [`Prompt::seat`]: crate::Prompt::seat
    /// [resumable]: crate::Prompt::resumable
    pub fn drop_declined(&mut self) -> Vec<Block> {
        let Some(end) = self.last_fallback() else {
            return Vec::new();
        };
        let answered: std::collections::BTreeSet<String> = self
            .iter()
            .filter_map(Block::server_tool_result_id)
            .map(String::from)
            .collect();
        // Each server call an unknown block after it answers, too. In range:
        // `i` is a block's own index, so `i + 1` is at most the length.
        let settled: Vec<bool> = self
            .iter()
            .enumerate()
            .map(|(i, block)| {
                block.server_side_use().is_some_and(|call| {
                    answered.contains(call.id.as_ref())
                        || answered_by_unknown(&self[i + 1..], &call.id)
                })
            })
            .collect();
        // In range: `settled` has one entry for every block.
        let keep = |i: usize, block: &Block| match block {
            Block::Thought { .. }
            | Block::RedactedThought { .. }
            | Block::ToolUse { .. } => false,
            // The one unknown block the API is known to refuse here. Any
            // other stays.
            Block::Other(block) => block.kind() != "connector_text",
            block => block.server_side_use().is_none() || settled[i],
        };
        let mut kept: Vec<Block> = Vec::with_capacity(self.len());
        let mut dropped = Vec::new();
        for (i, block) in self.0.drain(..end).enumerate() {
            if keep(i, &block) {
                kept.push(block);
                continue;
            }
            // A breakpoint isn't lost with its block.
            if let Some(marker) = block.cache_control()
                && let Some(holder) =
                    kept.iter_mut().rfind(|b| b.takes_auto_cache())
                && !holder.is_cached()
            {
                holder.cache_with(marker.clone());
            }
            dropped.push(block);
        }
        self.0.splice(0..0, kept);
        dropped
    }

    /// Every [`Block::McpToolListing`], in order: one for each MCP server the
    /// API asked for its tools. Use it to [`pin`] a list.
    ///
    /// [`pin`]: crate::tool::McpToolset::pin
    pub fn mcp_tool_listings(
        &self,
    ) -> impl Iterator<Item = &tool::McpToolListing> {
        self.0.iter().filter_map(|block| match block {
            Block::McpToolListing { listing } => Some(listing),
            _ => None,
        })
    }

    /// Push a [`Delta`] into the final [`Block`]. The types must be compatible
    /// or this will return a [`ContentMismatch`] error.
    ///
    /// It is an error to try to merge a single json delta into a content block,
    /// or to push a delta onto empty content ([`DeltaError::NoBlock`]). A
    /// [`Block::Other`] keeps any delta.
    pub fn push_delta(&mut self, delta: Delta) -> Result<(), DeltaError> {
        let keeps_any = self.last().is_some_and(Block::is_other);
        if let Delta::Json { .. } = &delta
            && !keeps_any
        {
            // It isn't possible to merge a single json delta into a content
            // block because ToolUse::input is a serde_json::Value and not a
            // string. Instead. FilterExt::with_tool_use should be used to
            // assemble tool use blocks.
            return Err(DeltaError::ContentMismatch {
                error: ContentMismatch {
                    from: delta.clone(),
                    to: stringify!(Content),
                },
            });
        }

        let Some(last) = self.0.last_mut() else {
            cold_path();
            return Err(DeltaError::NoBlock { delta });
        };
        last.merge_deltas(std::iter::once(delta))
    }

    /// Drains the blocks from the content.
    pub fn drain(&mut self) -> impl Iterator<Item = Block> + '_ {
        self.0.drain(..)
    }
}

/// Whether an [`Other`](Block::Other) block among the `later` ones answers the
/// server call `id`, by its `tool_use_id`. It may be the result of a server
/// tool newer than this crate, without which the call would look unanswered
/// for good and block the conversation. One *before* the call can't be.
pub(super) fn answered_by_unknown(later: &[Block], id: &str) -> bool {
    later.iter().any(|block| match block {
        Block::Other(block) => block.tool_use_id() == Some(id),
        _ => false,
    })
}

impl IntoIterator for Content {
    type Item = Block;
    type IntoIter = std::vec::IntoIter<Block>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for Content {
    /// Returns an iterator over the text as [`pulldown_cmark::Event`]s using
    /// custom [`Options`].
    ///
    /// [`Options`]: crate::markdown::Options
    #[cfg(feature = "markdown")]
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        use pulldown_cmark::Event;

        let it: Box<dyn Iterator<Item = Event<'_>> + '_> = Box::new(
            self.0
                .iter()
                .flat_map(move |part| part.markdown_events_custom(options)),
        );

        it
    }
}

#[cfg(not(feature = "markdown"))]
impl std::fmt::Display for Content {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        // This could be derived but the `Join` trait is not stable. Neither is
        // `Iterator::intersperse`. This also has fewer allocations.
        let mut iter = self.0.iter();
        if let Some(part) = iter.next() {
            write!(f, "{}", part)?;
            for part in iter {
                write!(f, "{}{}", Self::SEP, part)?;
            }
        }
        Ok(())
    }
}

#[cfg(feature = "dioxus")]
impl From<dioxus::html::FormData> for Content {
    fn from(data: dioxus::html::FormData) -> Self {
        data.value().into()
    }
}

#[cfg(feature = "markdown")]
impl std::fmt::Display for Content {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        use crate::markdown::ToMarkdown;

        self.write_markdown(f)
    }
}

impl Content {
    /// Separator for multi-part content when rendered using [`Display`]
    /// without the `markdown` feature.
    ///
    /// [`Display`]: std::fmt::Display
    pub const SEP: &'static str = "\n\n";
}

impl<T> From<T> for Content
where
    T: Into<Block>,
{
    fn from(block: T) -> Self {
        Self(vec![block.into()])
    }
}

impl<T> FromIterator<T> for Content
where
    T: Into<Block>,
{
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self(iter.into_iter().map(Into::into).collect())
    }
}

impl<T> Extend<T> for Content
where
    T: Into<Block>,
{
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        self.0.extend(iter.into_iter().map(Into::into));
    }
}

// I would love to have a conversion method form IntoIterator<Item = T> but
// that conflicts for str because in the future str might implement IntoIterator
// and Iterator. This is a workaround for now.

// I don't really like this because the generics mean a new function for every
// array size. But in most cases the array size is between 1 and 3 so it's not
// a big deal.
impl<T, const N: usize> From<[T; N]> for Content
where
    T: Into<Block>,
{
    fn from(blocks: [T; N]) -> Self {
        Self(blocks.into_iter().map(|t| t.into()).collect())
    }
}

impl From<&[&str]> for Content {
    fn from(text: &[&str]) -> Self {
        Self(text.iter().map(|t| (*t).into()).collect())
    }
}

impl<T> From<Vec<T>> for Content
where
    T: Into<Block>,
{
    fn from(blocks: Vec<T>) -> Self {
        Self(blocks.into_iter().map(Into::into).collect())
    }
}

/// A thinking [`Block`] on its own: what the API returns of the model's
/// thinking, and nothing else a [`Block`] can be.
///
/// The wire form is the [`Block::Thought`] or [`Block::RedactedThought`] it
/// converts to and from, byte for byte, so a [`Thought`] stored and later
/// put back into a conversation is still the block the API signed. Unlike
/// [`Block`] its schema does not recurse (a [`Block`] can hold a tool
/// result, which holds [`Content`]), so it inlines completely: a record
/// that keeps a turn's thinking can carry it as `Vec<Thought>`.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(inline))]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum Thought {
    /// See [`Block::Thought`]. On models that summarize their thinking,
    /// `thought` is the summary and `signature` covers the full thinking.
    #[serde(rename = "thinking")]
    Thinking {
        /// The thinking, or its summary
        #[serde(rename = "thinking")]
        thought: Cow<'static, str>,
        /// Signature over the thinking; empty from a provider that signs
        /// nothing
        #[serde(default)]
        signature: Cow<'static, str>,
    },
    /// See [`Block::RedactedThought`].
    #[serde(rename = "redacted_thinking")]
    Redacted {
        /// The encrypted thinking
        #[serde(rename = "data")]
        signature: Cow<'static, str>,
    },
}

impl Thought {
    /// The thinking's text; `None` when it was redacted
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Thinking { thought, .. } => Some(thought),
            Self::Redacted { .. } => None,
        }
    }
}

impl From<Thought> for Block {
    fn from(thought: Thought) -> Self {
        match thought {
            Thought::Thinking { thought, signature } => {
                Block::Thought { thought, signature }
            }
            Thought::Redacted { signature } => {
                Block::RedactedThought { signature }
            }
        }
    }
}

impl TryFrom<Block> for Thought {
    /// The block, when it is not a thinking block
    type Error = Block;

    fn try_from(block: Block) -> Result<Self, Self::Error> {
        match block {
            Block::Thought { thought, signature } => {
                Ok(Thought::Thinking { thought, signature })
            }
            Block::RedactedThought { signature } => {
                Ok(Thought::Redacted { signature })
            }
            other => Err(other),
        }
    }
}

impl Content {
    /// The latest summary among the [`Compaction`](Block::Compaction)
    /// blocks; `None` when there is no such block, or none with a summary.
    pub fn compaction_summary(&self) -> Option<&str> {
        self.iter().rev().find_map(|block| match block {
            Block::Compaction { content, .. } => content.as_deref(),
            _ => None,
        })
    }

    /// The thinking blocks, in order
    pub fn thoughts(&self) -> impl Iterator<Item = Thought> + '_ {
        self.iter()
            .filter_map(|block| Thought::try_from(block.clone()).ok())
    }
}

tagged_or_other! {
/// A [`Content`] [`Block`] of a [`Message`].
#[derive(
    Clone, Debug, Serialize, Hash, derive_more::IsVariant,
)]
#[cfg_attr(not(feature = "markdown"), derive(derive_more::Display))]
#[serde(rename_all = "snake_case")]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
// `BlockKind`: a fieldless mirror of this enum's variants, for the wire-coverage
// gate (`tests::wire_coverage`). `EnumIter` enumerates every variant; adding one
// here forces it through `is_wire` and, if wire-sourced, into a captured fixture.
// Both derive lines are `cfg_attr(test)`-gated, so `strum` stays a dev-dep and
// `BlockKind` exists only under test.
#[cfg_attr(test, derive(strum::EnumDiscriminants))]
#[cfg_attr(
    test,
    strum_discriminants(name(BlockKind), derive(strum::EnumIter, Hash))
)]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub enum Block {
    /// Text content.
    ///
    /// # Sanitization
    ///
    /// With the `langsan` feature, which is off by default, it is rewritten,
    /// in requests as in responses, to keep out [invisible text]. If any
    /// character is not allowed, everything **from the first such character to the last** is
    /// replaced by `[N BYTES SANITIZED]`, harmless text between them included.
    /// Among those not allowed are `\r` (so replace `\r\n` with `\n` first),
    /// the joiners and variation selectors of many emoji, and combining marks
    /// and right-to-left scripts. Without the feature text is sent and
    /// received as it is.
    ///
    /// [invisible text]: <https://arstechnica.com/security/2024/10/ai-chatbots-can-read-and-write-invisible-text-creating-an-ideal-covert-channel/>
    #[serde(alias = "text_delta")]
    #[cfg_attr(not(feature = "markdown"), display("{text}"))]
    Text {
        /// The actual text content.
        #[cfg_attr(feature = "json-schema", schemars(with = "String"))]
        text: crate::Text,
        /// What the text is based on, set by the API in responses: a
        /// [`Document`] or [`SearchResult`] with citations enabled, or a web
        /// search result.
        ///
        /// [`Document`]: Block::Document
        /// [`SearchResult`]: Block::SearchResult
        #[serde(default, skip_serializing_if = "Option::is_none")]
        citations: Option<Vec<Citation>>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Thinking content. Only the Assistant can send this. Send it back
    /// unchanged with the rest of its turn. Models that [preserve thinking]
    /// keep it in context, billed as input; others drop that of earlier turns.
    ///
    /// [preserve thinking]: <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
    #[serde(rename = "thinking")]
    #[cfg_attr(not(feature = "markdown"), display("{thought}"))]
    Thought {
        /// Complete Thought.
        ///
        /// # Security
        ///
        /// The `langsan` feature is not available for this field. This is
        /// because if we sanitize the thought and it is resubmitted the
        /// signature will not match and the API will reject the request. So it
        /// is up to the caller to handle user facing thought sanitization, the
        /// easiest solution to which is just not to show the thought to the
        /// user. This is only for the developer and the Assistant. If there is
        /// a need to show the thought, a Cow<'static, str> is convertable to a
        /// [`Text`](crate::Text).
        #[serde(rename = "thinking")]
        thought: Cow<'static, str>,
        /// Signature. Guarantees thought was not tampered with. It's up to the
        /// caller to not mix up the thought signatures. Anthropic will reject
        /// the request if the signature is invalid.
        #[serde(default)]
        signature: Cow<'static, str>,
    },
    /// Redacted thinking. Sometimes the system will redact the thinking content
    /// for safety reasons. The Assistant can still see the redacted content.
    #[cfg_attr(not(feature = "markdown"), display("[REDACTED]"))]
    #[serde(rename = "redacted_thinking")]
    RedactedThought {
        /// Allows the Assistant to see the redacted thought if it is provided.
        #[serde(rename = "data")]
        signature: Cow<'static, str>,
    },
    /// The API's summary of the conversation before it, from a [`Compact`]
    /// edit (unsigned) or a [`Compaction`] request (signed). Send it back
    /// exactly as it came: the edit's after the messages it summarizes, which
    /// the API then ignores, and the request's *first, in place of* them.
    ///
    /// Not shown by default, as it can repeat what the system prompt says to
    /// keep from the user. See [compaction].
    ///
    /// [`Compact`]: crate::prompt::Compact
    /// [`Compaction`]: crate::prompt::Compaction
    /// [compaction]: <https://platform.claude.com/docs/en/build-with-claude/compaction>
    #[cfg_attr(not(feature = "markdown"), display(""))]
    #[non_exhaustive]
    Compaction {
        /// The summary; `None` when the API could not write one, and then it
        /// ignores the block, so keep the messages.
        ///
        /// # Security
        ///
        /// As with a [`Thought`](Block::Thought), the `langsan` feature does
        /// not apply here: the signature covers this text.
        #[serde(default)]
        content: Option<Cow<'static, str>>,
        /// Opaque metadata of the API's, kept to be sent back.
        #[serde(default)]
        encrypted_content: Option<Cow<'static, str>>,
        /// Signature over the summary, on a block from a [`Compaction`]
        /// request.
        ///
        /// [`Compaction`]: crate::prompt::Compaction
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<Cow<'static, str>>,
        /// The [`ToolAddition`](Block::ToolAddition) and
        /// [`ToolRemoval`](Block::ToolRemoval) blocks that take
        /// [`Prompt::tools`] to the tools at the end of the summarized
        /// messages. The signature covers them: send them back as they came,
        /// with [`Beta::InlineTools`].
        ///
        /// [`Prompt::tools`]: crate::Prompt::tools
        /// [`Beta::InlineTools`]: crate::Beta::InlineTools
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_changes: Option<Vec<super::ToolChange>>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Image content.
    #[cfg_attr(not(feature = "markdown"), display("{}", image))]
    Image {
        #[serde(rename = "source")]
        /// The image: embedded, or a reference to one.
        image: Image,
        /// What the API may do to the image before the model sees it. See
        /// [`Block::image_with`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transformations: Option<ImageTransformations>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Document content (PDF, plain text, or custom content). Enable
    /// [`citations`] to have the model return [`Citation`]s on its response
    /// [`Text`] blocks.
    ///
    /// [`citations`]: Block::document_with_citations
    /// [`Text`]: Block::Text
    #[cfg_attr(not(feature = "markdown"), display("{}", source))]
    Document {
        /// The document source.
        #[serde(rename = "source")]
        source: DocumentSource,
        /// Optional title (passed to the model, not citable).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<Cow<'static, str>>,
        /// Optional context (passed to the model, not citable).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<Cow<'static, str>>,
        /// Enable citations for this document. The API refuses a request whose
        /// documents don't all agree.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        citations: Option<CitationsConfig>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// A [search result] to cite from, in a user message or a
    /// [`tool::Result`]. See [`SearchResult`].
    ///
    /// [search result]: <https://platform.claude.com/docs/en/build-with-claude/search-results>
    #[cfg_attr(not(feature = "markdown"), display("{}", result))]
    SearchResult {
        /// The search result.
        #[serde(flatten)]
        result: SearchResult,
    },
    /// A [file](crate::files) to place in the [code execution] container's
    /// input directory (`$INPUT_DIR`), for data the model should compute on
    /// rather than read. See [`Block::container_upload`].
    ///
    /// [code execution]: crate::tool::ServerMethodDef::code_execution
    #[cfg_attr(
        not(feature = "markdown"),
        display("[Container upload (file:{file_id})]")
    )]
    ContainerUpload {
        /// The uploaded file.
        file_id: FileId,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// [`Tool`] call. This should only be used with the [`Assistant`] role.
    ///
    /// [`Assistant`]: Role::Assistant
    /// [`Tool`]: crate::Tool
    // Default display is to hide this from the user.
    #[cfg_attr(not(feature = "markdown"), display(""))]
    ToolUse {
        /// Tool use input.
        #[serde(flatten)]
        call: tool::Use,
    },
    /// Result of a [`Tool`] call. This should only be used with the [`User`]
    /// role.
    ///
    /// [`User`]: Role::User
    /// [`Tool`]: crate::Tool
    #[cfg_attr(not(feature = "markdown"), display(""))]
    ToolResult {
        /// Tool result
        #[serde(flatten)]
        result: tool::Result,
    },
    /// A server tool invocation the API executed itself (`server_tool_use`),
    /// e.g. a [`web_search`]. Like [`Block::ToolUse`], but Anthropic ran it: its
    /// result block follows in the same assistant turn and you never return a
    /// [`tool::Result`]. The [`id`](tool::Use::id) carries a `srvtoolu_` prefix.
    ///
    /// [`web_search`]: crate::tool::ServerMethodDef::web_search
    #[cfg_attr(not(feature = "markdown"), display(""))]
    ServerToolUse {
        /// The server tool call.
        #[serde(flatten)]
        call: tool::Use,
    },
    /// Result of a [`web_search`] server tool call (`web_search_tool_result`),
    /// appearing in the assistant turn right after its
    /// [`ServerToolUse`](Block::ServerToolUse) block.
    ///
    /// [`web_search`]: crate::tool::ServerMethodDef::web_search
    #[cfg_attr(not(feature = "markdown"), display(""))]
    WebSearchToolResult {
        /// The [`id`](tool::Use::id) of the
        /// [`ServerToolUse`](Block::ServerToolUse) this answers.
        tool_use_id: Cow<'static, str>,
        /// The search results, or an error.
        content: WebSearchToolResultContent,
        /// Who invoked the search — set by the API on responses (e.g.
        /// [`Direct`](tool::KnownCaller::Direct)), omitted on the input side.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller: Option<tool::Caller>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Result of a [`web_fetch`] server tool call (`web_fetch_tool_result`),
    /// appearing in the assistant turn right after its
    /// [`ServerToolUse`](Block::ServerToolUse) block. Carries the fetched
    /// document (text or base64 PDF) and its source URL, or an error.
    ///
    /// [`web_fetch`]: crate::tool::ServerMethodDef::web_fetch
    #[cfg_attr(not(feature = "markdown"), display(""))]
    WebFetchToolResult {
        /// The [`id`](tool::Use::id) of the
        /// [`ServerToolUse`](Block::ServerToolUse) this answers.
        tool_use_id: Cow<'static, str>,
        /// The fetched document, or an error.
        content: WebFetchToolResultContent,
        /// Who invoked the fetch — set by the API on responses (e.g.
        /// [`Direct`](tool::KnownCaller::Direct)), omitted on the input side.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller: Option<tool::Caller>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Result of a [tool-search] server tool call (`tool_search_tool_result`),
    /// appearing in the assistant turn right after its
    /// [`ServerToolUse`](Block::ServerToolUse) block. Carries the
    /// [`tool_reference`](ToolReference)s the API discovered (and expands into
    /// full definitions automatically), or an error.
    ///
    /// [tool-search]: crate::tool::ServerMethodDef::tool_search_regex
    #[cfg_attr(not(feature = "markdown"), display(""))]
    ToolSearchToolResult {
        /// The [`id`](tool::Use::id) of the
        /// [`ServerToolUse`](Block::ServerToolUse) this answers.
        tool_use_id: Cow<'static, str>,
        /// The discovered tool references, or an error.
        content: ToolSearchToolResultContent,
        /// Who invoked the search — set by the API on responses (e.g.
        /// [`Direct`](tool::KnownCaller::Direct)), omitted on the input side.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller: Option<tool::Caller>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// A `tool_reference` block naming a [`defer_loading`] tool to expand. Used
    /// to implement [custom client-side tool search]: a custom tool returns
    /// these in its [`tool::Result`] content (a [`User`] turn) and the API
    /// expands each into the matching tool's full definition. (The server-side
    /// tool-search tool instead nests [`ToolReference`]s in a
    /// [`ToolSearchToolResult`](Block::ToolSearchToolResult).)
    ///
    /// [`defer_loading`]: crate::tool::CustomMethodDef::defer_loading
    /// [custom client-side tool search]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/tool-search-tool#custom-tool-search-implementation>
    /// [`tool::Result`]: crate::tool::Result
    /// [`User`]: Role::User
    #[cfg_attr(not(feature = "markdown"), display(""))]
    ToolReference {
        /// The [`name`](crate::tool::MethodDef::name) of the tool to expand.
        tool_name: Cow<'static, str>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Result of a [code execution] server tool call
    /// (`code_execution_tool_result`) — the captured `stdout`/`stderr`/exit
    /// code after the container finished running the model's code, including
    /// any [programmatic tool calls] it made. Appears in the assistant turn
    /// after its `code_execution` [`ServerToolUse`](Block::ServerToolUse) block.
    ///
    /// [code execution]: crate::tool::ServerMethodDef::code_execution
    /// [programmatic tool calls]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    #[cfg_attr(not(feature = "markdown"), display(""))]
    CodeExecutionToolResult {
        /// The [`id`](tool::Use::id) of the `code_execution`
        /// [`ServerToolUse`](Block::ServerToolUse) this answers.
        tool_use_id: Cow<'static, str>,
        /// The execution outcome.
        content: CodeExecutionResultContent,
        /// Who invoked the execution — set by the API on responses, omitted on
        /// the input side.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller: Option<tool::Caller>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Result of the `bash_code_execution` sub-tool
    /// (`bash_code_execution_tool_result`) — the captured `stdout`/`stderr`/exit
    /// code of a shell command run inside a [code execution] container, or a
    /// tool-level [error](BashCodeExecutionResultContent::Error). Unlocked
    /// alongside [`TextEditorCodeExecutionToolResult`](Self::TextEditorCodeExecutionToolResult)
    /// whenever the [code execution] tool is enabled; appears in the assistant
    /// turn after its `server_tool_use` block.
    ///
    /// [code execution]: crate::tool::ServerMethodDef::code_execution
    #[cfg_attr(not(feature = "markdown"), display(""))]
    BashCodeExecutionToolResult {
        /// The [`id`](tool::Use::id) of the `bash_code_execution`
        /// [`ServerToolUse`](Block::ServerToolUse) this answers.
        tool_use_id: Cow<'static, str>,
        /// The command output, or a tool-level error.
        content: BashCodeExecutionResultContent,
        /// Who invoked the execution — set by the API on responses, omitted on
        /// the input side.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller: Option<tool::Caller>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Result of the `text_editor_code_execution` sub-tool
    /// (`text_editor_code_execution_tool_result`) — a
    /// [view](TextEditorCodeExecutionResultContent::View),
    /// [create](TextEditorCodeExecutionResultContent::Create), or
    /// [str_replace](TextEditorCodeExecutionResultContent::StrReplace) outcome
    /// from a [code execution] container, or a tool-level
    /// [error](TextEditorCodeExecutionResultContent::Error). Unlocked alongside
    /// [`BashCodeExecutionToolResult`](Self::BashCodeExecutionToolResult)
    /// whenever the [code execution] tool is enabled.
    ///
    /// [code execution]: crate::tool::ServerMethodDef::code_execution
    #[cfg_attr(not(feature = "markdown"), display(""))]
    TextEditorCodeExecutionToolResult {
        /// The [`id`](tool::Use::id) of the `text_editor_code_execution`
        /// [`ServerToolUse`](Block::ServerToolUse) this answers.
        tool_use_id: Cow<'static, str>,
        /// The file operation outcome, or a tool-level error.
        content: TextEditorCodeExecutionResultContent,
        /// Who invoked the execution — set by the API on responses, omitted on
        /// the input side.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller: Option<tool::Caller>,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Where one model declined and another took over, with
    /// [`Prompt::fallbacks`]: the blocks after it are the second model's.
    /// Send it back where it was, with [`Beta::ServerSideFallback`].
    ///
    /// Each model that ran and declined leaves one, so there is none when the
    /// API went straight to the fallback model: see
    /// [`response::Message::used_fallback`] for which kind answered.
    ///
    /// [`Prompt::fallbacks`]: crate::Prompt::fallbacks
    /// [`Beta::ServerSideFallback`]: crate::Beta::ServerSideFallback
    #[cfg_attr(not(feature = "markdown"), display(""))]
    #[non_exhaustive]
    Fallback {
        /// The model that declined.
        from: super::FallbackInfo,
        /// The model that took over.
        to: super::FallbackInfo,
        /// Why.
        trigger: super::FallbackTrigger,
    },
    /// A call the API made to a tool of an [`McpServer`] (`mcp_tool_use`).
    /// Like [`ServerToolUse`](Block::ServerToolUse), it is not yours to
    /// answer: its [`McpToolResult`](Block::McpToolResult) follows in the same
    /// assistant turn. The [`id`](tool::Use::id) has an `mcptoolu_` prefix.
    ///
    /// [`McpServer`]: crate::tool::McpServer
    #[cfg_attr(not(feature = "markdown"), display(""))]
    #[non_exhaustive]
    McpToolUse {
        /// The call, its [`name`](tool::Use::name) as the server lists it.
        #[serde(flatten)]
        call: tool::Use,
        /// The [`McpServer::name`](crate::tool::McpServer::name) called.
        server_name: Cow<'static, str>,
    },
    /// Result of an [`McpToolUse`](Block::McpToolUse) (`mcp_tool_result`),
    /// after it in the assistant turn. Third-party content: don't trust it.
    #[cfg_attr(not(feature = "markdown"), display(""))]
    #[non_exhaustive]
    McpToolResult {
        /// The [`id`](tool::Use::id) of the
        /// [`McpToolUse`](Block::McpToolUse) this answers.
        tool_use_id: Cow<'static, str>,
        /// Whether the tool reported an error. The model sees it, and the
        /// turn goes on.
        #[serde(default)]
        is_error: bool,
        /// What the tool returned.
        #[serde(default)]
        content: McpToolResultContent,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// The tools an [`McpServer`] had when the API asked for them
    /// (`mcp_tool_listing`), which starts a response under
    /// [`Beta::McpClient20260915`] or later. So the first block of a response
    /// is not always the model's. Send it back unchanged.
    ///
    /// [`McpServer`]: crate::tool::McpServer
    /// [`Beta::McpClient20260915`]: crate::Beta::McpClient20260915
    #[cfg_attr(not(feature = "markdown"), display(""))]
    McpToolListing {
        /// The server and its tools.
        #[serde(flatten)]
        listing: tool::McpToolListing,
    },
    /// Advice from the [`Advisor`](crate::tool::Advisor)
    /// (`advisor_tool_result`), in the assistant turn right after its
    /// [`ServerToolUse`](Block::ServerToolUse) block.
    #[cfg_attr(not(feature = "markdown"), display(""))]
    #[non_exhaustive]
    AdvisorToolResult {
        /// The [`id`](tool::Use::id) of the
        /// [`ServerToolUse`](Block::ServerToolUse) this answers.
        tool_use_id: Cow<'static, str>,
        /// The advice, or an error.
        content: AdvisorToolResultContent,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// The browser's tabs after a call, in the content of a browser
    /// toolset's [`tool::Result`] and nowhere else. See [`BrowserState`].
    #[cfg_attr(not(feature = "markdown"), display(""))]
    BrowserState {
        /// The tabs, and what changed.
        #[serde(flatten)]
        state: BrowserState,
    },
    /// Offers the model a tool from here on, in a [`System`](Role::System)
    /// message only. See [`SystemMessage::add_tool`], which makes one. Needs
    /// [`Beta::InlineTools`].
    ///
    /// [`Beta::InlineTools`]: crate::Beta::InlineTools
    #[cfg_attr(not(feature = "markdown"), display(""))]
    #[non_exhaustive]
    ToolAddition {
        /// The tool: its definition, or the name of one there already.
        tool: super::ToolOffer,
        /// Use prompt caching. See [`Block::cache`] for more information. A
        /// marker in the definition counts too, but only one may be set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// Withdraws a tool from here on, in a [`System`](Role::System) message
    /// only. See [`SystemMessage::remove_tool`], which makes one. Needs
    /// [`Beta::InlineTools`].
    ///
    /// [`Beta::InlineTools`]: crate::Beta::InlineTools
    #[cfg_attr(not(feature = "markdown"), display(""))]
    #[non_exhaustive]
    ToolRemoval {
        /// The tool.
        tool: super::ToolTarget,
        /// Use prompt caching. See [`Block::cache`] for more information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
}

/// A block of a `type` this crate doesn't know, from the API: kept as it
/// came, and sent back so. Nothing in the crate acts on it: a tool call
/// among them is never run. See [`UnknownBlock`], and
/// [`Content::has_unknown`] to find them.
///
/// Only a *new* type is one. A known type with something wrong in it does
/// not deserialize.
#[cfg_attr(not(feature = "markdown"), display(""))]
Other(UnknownBlock)

#[cfg_attr(not(feature = "markdown"), derive(derive_more::Display))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
as TaggedBlock, "Block"
}

/// The `content` of a [`Block::McpToolResult`].
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(untagged)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum McpToolResultContent {
    /// [`Text`](Block::Text) blocks and, with [`Beta::McpClient20261121`],
    /// base64 [`Image`](Block::Image)s. An image the API [leaves out] becomes
    /// a text block that says so.
    ///
    /// [`Beta::McpClient20261121`]: crate::Beta::McpClient20261121
    /// [leaves out]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector#handle-images-that-the-api-leaves-out>
    Blocks(Content),
    /// A shape this crate doesn't model yet, preserved verbatim so it
    /// round-trips.
    Other(serde_json::Value),
}

impl Default for McpToolResultContent {
    /// No blocks.
    fn default() -> Self {
        Self::Blocks(Content(Vec::new()))
    }
}

impl<T> From<T> for McpToolResultContent
where
    T: Into<Content>,
{
    fn from(content: T) -> Self {
        Self::Blocks(content.into())
    }
}

/// The `content` of a [`Block::CodeExecutionToolResult`]: the captured output
/// of the container run, or a tool-level error. Code that *ran* but failed is
/// still a [`Result`](Self::Result), with the failure reported in-band via
/// [`return_code`](Self::Result::return_code) / `stderr` /
/// [`abort_reason`](Self::Result::abort_reason).
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum CodeExecutionResultContent {
    /// The code ran.
    #[serde(rename = "code_execution_result")]
    #[non_exhaustive]
    Result {
        /// Captured standard output.
        stdout: Cow<'static, str>,
        /// Captured standard error (a Python traceback, `TimeoutError`, …).
        stderr: Cow<'static, str>,
        /// Process exit code — `0` on success.
        return_code: i64,
        /// Files the code wrote to the sandbox's `$OUTPUT_DIR`.
        #[serde(default)]
        content: Vec<CodeExecutionOutput>,
        /// Why the run aborted, if it did. Undocumented but always present on
        /// the wire (explicit `null` when it ran to completion), so it is
        /// serialized even when [`None`] to round-trip the captured bytes.
        #[serde(default)]
        abort_reason: Option<Cow<'static, str>>,
    },
    /// The code ran and called [`web_search`](crate::tool::WebSearch) ([dynamic
    /// filtering]), so its output is encrypted like a search result's: the
    /// model reads it, you pass it back verbatim.
    ///
    /// [dynamic filtering]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool#dynamic-filtering>
    #[serde(rename = "encrypted_code_execution_result")]
    #[non_exhaustive]
    Encrypted {
        /// Captured standard output, encrypted.
        encrypted_stdout: Cow<'static, str>,
        /// Captured standard error, in the clear.
        stderr: Cow<'static, str>,
        /// Process exit code — `0` on success.
        return_code: i64,
        /// Files the code wrote to the sandbox's `$OUTPUT_DIR`.
        #[serde(default)]
        content: Vec<CodeExecutionOutput>,
    },
    /// The tool itself failed before (or instead of) running the code.
    #[serde(rename = "code_execution_tool_result_error")]
    #[non_exhaustive]
    Error {
        /// The error code (e.g. `unavailable`, `execution_time_exceeded`,
        /// `too_many_requests`, `invalid_tool_input`).
        error_code: Cow<'static, str>,
        /// A human-readable message, when there is one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<Cow<'static, str>>,
    },
    /// A shape this crate doesn't model yet, preserved verbatim so it
    /// round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// Each modeled variant has a constructor, for mocks and providers.
impl CodeExecutionResultContent {
    /// A [`Result`](Self::Result): the code ran, to completion unless there
    /// is an `abort_reason`.
    pub fn result(
        stdout: impl Into<Cow<'static, str>>,
        stderr: impl Into<Cow<'static, str>>,
        return_code: i64,
        content: Vec<CodeExecutionOutput>,
        abort_reason: Option<Cow<'static, str>>,
    ) -> Self {
        Self::Result {
            stdout: stdout.into(),
            stderr: stderr.into(),
            return_code,
            content,
            abort_reason,
        }
    }

    /// An [`Encrypted`](Self::Encrypted) result. Made-up output does for a
    /// test, but the API refuses it.
    pub fn encrypted(
        encrypted_stdout: impl Into<Cow<'static, str>>,
        stderr: impl Into<Cow<'static, str>>,
        return_code: i64,
        content: Vec<CodeExecutionOutput>,
    ) -> Self {
        Self::Encrypted {
            encrypted_stdout: encrypted_stdout.into(),
            stderr: stderr.into(),
            return_code,
            content,
        }
    }

    /// An [`Error`](Self::Error), by its code.
    pub fn error(
        error_code: impl Into<Cow<'static, str>>,
        error_message: Option<Cow<'static, str>>,
    ) -> Self {
        Self::Error {
            error_code: error_code.into(),
            error_message,
        }
    }
}

/// A file code emitted into the sandbox's `$OUTPUT_DIR` (the
/// `code_execution_output` object), as [`BashCodeExecutionOutput`] is for a
/// bash command.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type", rename = "code_execution_output")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "CodeExecutionOutput",
        transform = crate::json_schema::Tag("code_execution_output")
    )
)]
#[non_exhaustive]
pub struct CodeExecutionOutput {
    /// The [Files API](crate::files) id of the emitted file.
    pub file_id: FileId,
}

impl CodeExecutionOutput {
    /// An output file, by its Files API id.
    pub fn new(file_id: impl Into<FileId>) -> Self {
        Self {
            file_id: file_id.into(),
        }
    }
}

/// The `content` of a [`Block::BashCodeExecutionToolResult`]: the captured
/// output of a `bash_code_execution` command, or a tool-level error. A command
/// that *ran* but exited non-zero is still a [`Result`](Self::Result) with the
/// failure reported in-band via [`return_code`](Self::Result::return_code) /
/// `stderr`; the [`Error`](Self::Error) variant is for the sub-tool itself
/// failing (e.g. `unavailable`, `output_file_too_large`).
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum BashCodeExecutionResultContent {
    /// The command ran (its own exit code is in [`return_code`](Self::Result::return_code)).
    #[serde(rename = "bash_code_execution_result")]
    #[non_exhaustive]
    Result {
        /// Captured standard output.
        stdout: Cow<'static, str>,
        /// Captured standard error.
        stderr: Cow<'static, str>,
        /// Process exit code — `0` on success.
        return_code: i64,
        /// Files the command wrote to the sandbox's `$OUTPUT_DIR`, each a
        /// [`file_id`](BashCodeExecutionOutput::file_id) to fetch with
        /// [`Client::download_file`](crate::Client). Empty for plain
        /// `stdout`/`stderr` runs — a file only surfaces here when the
        /// command places it in `$OUTPUT_DIR` (writing to `/tmp` or the cwd
        /// does *not* register it).
        #[serde(default)]
        content: Vec<BashCodeExecutionOutput>,
    },
    /// The sub-tool itself failed before (or instead of) running the command.
    #[serde(rename = "bash_code_execution_tool_result_error")]
    #[non_exhaustive]
    Error {
        /// The error code (e.g. `unavailable`, `execution_time_exceeded`,
        /// `output_file_too_large`, `too_many_requests`, `container_expired`).
        error_code: Cow<'static, str>,
        /// A human-readable message. Undocumented but present on the wire when
        /// the sandbox has one to give.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<Cow<'static, str>>,
    },
    /// A shape this crate doesn't model yet, preserved verbatim so it
    /// round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// Each modeled variant has a constructor, for mocks and providers.
impl BashCodeExecutionResultContent {
    /// A [`Result`](Self::Result): the command ran.
    pub fn result(
        stdout: impl Into<Cow<'static, str>>,
        stderr: impl Into<Cow<'static, str>>,
        return_code: i64,
        content: Vec<BashCodeExecutionOutput>,
    ) -> Self {
        Self::Result {
            stdout: stdout.into(),
            stderr: stderr.into(),
            return_code,
            content,
        }
    }

    /// An [`Error`](Self::Error), by its code.
    pub fn error(
        error_code: impl Into<Cow<'static, str>>,
        error_message: Option<Cow<'static, str>>,
    ) -> Self {
        Self::Error {
            error_code: error_code.into(),
            error_message,
        }
    }
}

/// A file a `bash_code_execution` command emitted into the sandbox's
/// `$OUTPUT_DIR` (the `bash_code_execution_output` object), referenced by
/// [`file_id`](Self::file_id). Fetch its bytes with
/// [`Client::download_file`](crate::Client).
///
/// The container only registers a file here when the command writes it under
/// `$OUTPUT_DIR`; files left in `/tmp` or the working directory do not appear.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type", rename = "bash_code_execution_output")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "BashCodeExecutionOutput",
        transform = crate::json_schema::Tag("bash_code_execution_output")
    )
)]
#[non_exhaustive]
pub struct BashCodeExecutionOutput {
    /// The [Files API](crate::files) id of the emitted file.
    pub file_id: FileId,
}

impl BashCodeExecutionOutput {
    /// An output file, by its Files API id.
    pub fn new(file_id: impl Into<FileId>) -> Self {
        Self {
            file_id: file_id.into(),
        }
    }
}

/// The `content` of a [`Block::TextEditorCodeExecutionToolResult`]: the outcome
/// of a `text_editor_code_execution` operation. The wire `type` discriminates
/// per command — a [`View`](Self::View), [`Create`](Self::Create), or
/// [`StrReplace`](Self::StrReplace) success, or an [`Error`](Self::Error).
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum TextEditorCodeExecutionResultContent {
    /// A `view` of a file's contents.
    #[serde(rename = "text_editor_code_execution_view_result")]
    #[non_exhaustive]
    View {
        /// The kind of file viewed: `text`, `image` or `pdf`.
        file_type: Cow<'static, str>,
        /// The file contents shown, in base64 for an image.
        content: Cow<'static, str>,
        /// Number of lines returned. This and the next two are an explicit
        /// `null` on the wire for a file without lines (an image).
        #[serde(default)]
        num_lines: Option<i64>,
        /// The 1-based line the view starts at.
        #[serde(default)]
        start_line: Option<i64>,
        /// Total number of lines in the file.
        #[serde(default)]
        total_lines: Option<i64>,
    },
    /// A `create` outcome.
    #[serde(rename = "text_editor_code_execution_create_result")]
    #[non_exhaustive]
    Create {
        /// Whether the file already existed (an overwrite rather than a new
        /// file).
        is_file_update: bool,
    },
    /// A `str_replace` outcome — the unified-diff hunk of the edit. Field names
    /// are the wire's snake_case (`old_start` …).
    #[serde(rename = "text_editor_code_execution_str_replace_result")]
    #[non_exhaustive]
    StrReplace {
        /// The 1-based start line of the replaced region.
        #[serde(default)]
        old_start: Option<i64>,
        /// The number of lines replaced.
        #[serde(default)]
        old_lines: Option<i64>,
        /// The 1-based start line of the new region.
        #[serde(default)]
        new_start: Option<i64>,
        /// The number of new lines.
        #[serde(default)]
        new_lines: Option<i64>,
        /// The diff lines (`-`/`+` prefixed, plus `\ No newline …` markers).
        #[serde(default)]
        lines: Option<Vec<Cow<'static, str>>>,
    },
    /// The sub-tool failed (e.g. `file_not_found`, `string_not_found`).
    #[serde(rename = "text_editor_code_execution_tool_result_error")]
    #[non_exhaustive]
    Error {
        /// The error code (e.g. `file_not_found`, `string_not_found`,
        /// `unavailable`).
        error_code: Cow<'static, str>,
        /// A human-readable message. Undocumented but present on the wire when
        /// the sandbox has one to give.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<Cow<'static, str>>,
    },
    /// A shape this crate doesn't model yet, preserved verbatim so it
    /// round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// Each modeled variant has a constructor, for mocks and providers.
impl TextEditorCodeExecutionResultContent {
    /// A [`View`](Self::View) of a file. The three line numbers are `None`
    /// for a file without lines (an image).
    pub fn view(
        file_type: impl Into<Cow<'static, str>>,
        content: impl Into<Cow<'static, str>>,
        num_lines: Option<i64>,
        start_line: Option<i64>,
        total_lines: Option<i64>,
    ) -> Self {
        Self::View {
            file_type: file_type.into(),
            content: content.into(),
            num_lines,
            start_line,
            total_lines,
        }
    }

    /// A [`Create`](Self::Create) outcome.
    pub fn create(is_file_update: bool) -> Self {
        Self::Create { is_file_update }
    }

    /// A [`StrReplace`](Self::StrReplace) outcome: the `(start, lines)` of
    /// the old region and of the new, as in a diff's hunk header, and the
    /// diff's lines.
    pub fn str_replace<L>(
        (old_start, old_lines): (i64, i64),
        (new_start, new_lines): (i64, i64),
        lines: L,
    ) -> Self
    where
        L: IntoIterator,
        L::Item: Into<Cow<'static, str>>,
    {
        Self::StrReplace {
            old_start: Some(old_start),
            old_lines: Some(old_lines),
            new_start: Some(new_start),
            new_lines: Some(new_lines),
            lines: Some(lines.into_iter().map(Into::into).collect()),
        }
    }

    /// An [`Error`](Self::Error), by its code.
    pub fn error(
        error_code: impl Into<Cow<'static, str>>,
        error_message: Option<Cow<'static, str>>,
    ) -> Self {
        Self::Error {
            error_code: error_code.into(),
            error_message,
        }
    }
}

/// The `content` of a [`Block::WebSearchToolResult`]: either the search results
/// or an error.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(untagged)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum WebSearchToolResultContent {
    /// Successful search results.
    Results(Vec<WebSearchResult>),
    /// The search failed.
    Error(WebSearchToolError),
    /// A shape this crate doesn't model yet, preserved verbatim so it
    /// round-trips.
    Other(serde_json::Value),
}

/// A single result in a [`Block::WebSearchToolResult`], cited on the model's
/// response [`Text`](Block::Text) blocks via
/// [`Citation::WebSearchResultLocation`].
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type", rename = "web_search_result")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "WebSearchResult",
        transform = crate::json_schema::Tag("web_search_result")
    )
)]
#[non_exhaustive]
pub struct WebSearchResult {
    /// The result URL.
    pub url: Cow<'static, str>,
    /// The result title.
    pub title: Cow<'static, str>,
    /// Opaque content the model uses to cite this result. Pass it back verbatim
    /// when echoing the turn (e.g. to continue a [`pause_turn`]).
    ///
    /// [`pause_turn`]: crate::response::StopReason::PauseTurn
    pub encrypted_content: Cow<'static, str>,
    /// Approximate age of the page, e.g. `"3 days ago"`. The API sends this on
    /// every result, explicitly `null` when unknown — so it is always
    /// serialized (not skipped) to round-trip the wire exactly.
    #[serde(default)]
    pub page_age: Option<Cow<'static, str>>,
}

/// An error reported in a [`Block::WebSearchToolResult`].
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type", rename = "web_search_tool_result_error")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "WebSearchToolError",
        transform = crate::json_schema::Tag("web_search_tool_result_error")
    )
)]
#[non_exhaustive]
pub struct WebSearchToolError {
    /// The error code, e.g. `"max_uses_exceeded"`, `"too_many_requests"`,
    /// `"query_too_long"`, `"request_too_large"`, `"invalid_tool_input"`, or
    /// `"unavailable"`.
    pub error_code: Cow<'static, str>,
}

impl WebSearchResult {
    /// A result with no [`page_age`](Self::page_age). A made-up
    /// [`encrypted_content`](Self::encrypted_content) does for a test, but the
    /// API refuses it.
    pub fn new(
        url: impl Into<Cow<'static, str>>,
        title: impl Into<Cow<'static, str>>,
        encrypted_content: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            url: url.into(),
            title: title.into(),
            encrypted_content: encrypted_content.into(),
            page_age: None,
        }
    }

    /// Set the approximate [age of the page](Self::page_age).
    pub fn page_age(mut self, page_age: impl Into<Cow<'static, str>>) -> Self {
        self.page_age = Some(page_age.into());
        self
    }
}

impl WebSearchToolError {
    /// An error, by its code.
    pub fn new(error_code: impl Into<Cow<'static, str>>) -> Self {
        Self {
            error_code: error_code.into(),
        }
    }
}

/// The `content` of a [`Block::WebFetchToolResult`]: either the fetched
/// document or an error. Tagged on `type` (both arms carry one).
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum WebFetchToolResultContent {
    /// The fetch succeeded.
    #[serde(rename = "web_fetch_result")]
    #[non_exhaustive]
    Result {
        /// The URL that was fetched.
        url: Cow<'static, str>,
        /// The fetched content as a document block.
        content: FetchedDocument,
        /// ISO-8601 timestamp of when the content was retrieved, e.g.
        /// `"2025-08-25T10:30:00Z"`; documented as nullable.
        #[serde(default)]
        retrieved_at: Option<Cow<'static, str>>,
    },
    /// The fetch failed.
    #[serde(rename = "web_fetch_tool_result_error")]
    #[non_exhaustive]
    Error {
        /// The error code, e.g. `"url_not_accessible"`, `"url_not_allowed"`,
        /// `"url_too_long"`, `"url_not_in_prior_context"` (see
        /// [`WebFetch::url_sources`]), `"too_many_requests"`,
        /// `"unsupported_content_type"`, `"content_too_large"`,
        /// `"max_uses_exceeded"`, `"invalid_tool_input"`, or `"unavailable"`.
        ///
        /// [`WebFetch::url_sources`]: crate::tool::WebFetch::url_sources
        error_code: Cow<'static, str>,
    },
    /// A shape this crate doesn't model yet, preserved verbatim so it
    /// round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// Each modeled variant has a constructor, for mocks and providers.
impl WebFetchToolResultContent {
    /// A [`Result`](Self::Result): the page was fetched.
    pub fn result(
        url: impl Into<Cow<'static, str>>,
        content: FetchedDocument,
        retrieved_at: Option<Cow<'static, str>>,
    ) -> Self {
        Self::Result {
            url: url.into(),
            content,
            retrieved_at,
        }
    }

    /// An [`Error`](Self::Error), by its code.
    pub fn error(error_code: impl Into<Cow<'static, str>>) -> Self {
        Self::Error {
            error_code: error_code.into(),
        }
    }
}

/// The `document` block nested in a successful [`Block::WebFetchToolResult`].
/// Mirrors a [`Block::Document`] but only carries the fields the API returns
/// for a fetch: the [`source`](FetchedDocument::source) (plain text or a
/// base64 PDF), an optional [`title`](FetchedDocument::title), and whether
/// [`citations`](FetchedDocument::citations) are enabled.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type", rename = "document")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "FetchedDocument",
        transform = crate::json_schema::Tag("document")
    )
)]
#[non_exhaustive]
pub struct FetchedDocument {
    /// The fetched content: [`text/plain`] for web pages, base64
    /// [`application/pdf`] for PDFs.
    ///
    /// [`text/plain`]: DocumentSource::PlainText
    /// [`application/pdf`]: DocumentSource::Base64
    pub source: DocumentSource,
    /// The document title, when the page provided one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Cow<'static, str>>,
    /// Whether citations were enabled (mirrors the [`WebFetch`] tool's
    /// [`citations`] config).
    ///
    /// [`WebFetch`]: crate::tool::WebFetch
    /// [`citations`]: crate::tool::WebFetch::citations
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citations: Option<CitationsConfig>,
}

impl FetchedDocument {
    /// A fetched document with no title or citations config.
    pub fn new(source: DocumentSource) -> Self {
        Self {
            source,
            title: None,
            citations: None,
        }
    }

    /// Set the document [`title`](Self::title).
    pub fn title(mut self, title: impl Into<Cow<'static, str>>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set whether [`citations`](Self::citations) are enabled.
    pub fn citations(mut self, enabled: bool) -> Self {
        self.citations = Some(CitationsConfig { enabled });
        self
    }
}

/// The `content` of a [`Block::ToolSearchToolResult`]: either the discovered
/// tool references or an error. Tagged on `type` (unlike the untagged
/// [`WebSearchToolResultContent`], both arms here are objects carrying a
/// `type`).
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ToolSearchToolResultContent {
    /// The tools the search discovered. The API expands each
    /// [`ToolReference`] into the matching deferred tool's full definition
    /// before the model sees it.
    #[serde(rename = "tool_search_tool_search_result")]
    #[non_exhaustive]
    Results {
        /// The discovered references, in relevance order (3–5 per search).
        tool_references: Vec<ToolReference>,
    },
    /// The search failed.
    #[serde(rename = "tool_search_tool_result_error")]
    #[non_exhaustive]
    Error {
        /// The error code, e.g. `"invalid_tool_input"` (a bad pattern),
        /// `"too_many_requests"`, or `"unavailable"`.
        error_code: Cow<'static, str>,
        /// A human-readable message, when there is one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<Cow<'static, str>>,
    },
    /// A shape this crate doesn't model yet, preserved verbatim so it
    /// round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// Each modeled variant has a constructor, for mocks and providers.
impl ToolSearchToolResultContent {
    /// The [`Results`](Self::Results) of a search, in relevance order.
    pub fn results(
        tool_references: impl IntoIterator<Item = ToolReference>,
    ) -> Self {
        Self::Results {
            tool_references: tool_references.into_iter().collect(),
        }
    }

    /// An [`Error`](Self::Error), by its code.
    pub fn error(
        error_code: impl Into<Cow<'static, str>>,
        error_message: Option<Cow<'static, str>>,
    ) -> Self {
        Self::Error {
            error_code: error_code.into(),
            error_message,
        }
    }
}

/// The `content` of a [`Block::AdvisorToolResult`]. Which of the first two it
/// is [depends on the advisor]: Claude Opus 4.6 to 4.8, Sonnet 4.6 and
/// Sonnet 5 advise in the open, and the rest encrypted.
///
/// [depends on the advisor]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/advisor-tool#result-variants>
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum AdvisorToolResultContent {
    /// Advice to read.
    #[serde(rename = "advisor_result")]
    #[non_exhaustive]
    Result {
        /// The advice.
        text: Cow<'static, str>,
        /// Why the advisor stopped. Only sent when the tool sets
        /// [`max_tokens`](crate::tool::Advisor::max_tokens).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<response::StopReason>,
    },
    /// Advice only the model that asked can read.
    #[serde(rename = "advisor_redacted_result")]
    #[non_exhaustive]
    Redacted {
        /// The advice, encrypted. Send it back unchanged.
        encrypted_content: Cow<'static, str>,
        /// Why the advisor stopped. Only sent when the tool sets
        /// [`max_tokens`](crate::tool::Advisor::max_tokens).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<response::StopReason>,
    },
    /// The advisor could not be consulted, and the turn went on without.
    #[serde(rename = "advisor_tool_result_error")]
    #[non_exhaustive]
    Error {
        /// The error code: `"max_uses_exceeded"`, `"prompt_too_long"`,
        /// `"too_many_requests"`, `"overloaded"`, `"model_not_found"`,
        /// `"execution_time_exceeded"`, or `"unavailable"`.
        error_code: Cow<'static, str>,
    },
    /// A shape this crate doesn't model yet, preserved verbatim so it
    /// round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// Each modeled variant has a constructor, for mocks and providers.
impl AdvisorToolResultContent {
    /// A [`Result`](Self::Result): advice in the open.
    pub fn result(
        text: impl Into<Cow<'static, str>>,
        stop_reason: Option<response::StopReason>,
    ) -> Self {
        Self::Result {
            text: text.into(),
            stop_reason,
        }
    }

    /// A [`Redacted`](Self::Redacted) result. Made-up content does for a
    /// test, but the API refuses it.
    pub fn redacted(
        encrypted_content: impl Into<Cow<'static, str>>,
        stop_reason: Option<response::StopReason>,
    ) -> Self {
        Self::Redacted {
            encrypted_content: encrypted_content.into(),
            stop_reason,
        }
    }

    /// An [`Error`](Self::Error), by its code.
    pub fn error(error_code: impl Into<Cow<'static, str>>) -> Self {
        Self::Error {
            error_code: error_code.into(),
        }
    }

    /// The advice, if it is in the open.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Result { text, .. } => Some(text),
            _ => None,
        }
    }
}

/// A pointer to a deferred tool discovered by the [tool-search
/// tool](crate::tool::ServerMethodDef::tool_search_regex), naming a tool whose full
/// definition lives in the request's tools array with
/// [`defer_loading`](crate::tool::CustomMethodDef::defer_loading) set. Appears in
/// [`ToolSearchToolResultContent::Results`].
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type", rename = "tool_reference")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "ToolReference",
        transform = crate::json_schema::Tag("tool_reference")
    )
)]
#[non_exhaustive]
pub struct ToolReference {
    /// The [`name`](crate::tool::MethodDef::name) of the discovered tool.
    pub tool_name: Cow<'static, str>,
}

impl ToolReference {
    /// A reference to a deferred tool, by name.
    pub fn new(tool_name: impl Into<Cow<'static, str>>) -> Self {
        Self {
            tool_name: tool_name.into(),
        }
    }
}

#[cfg(feature = "markdown")]
impl std::fmt::Display for Block {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        use crate::markdown::ToMarkdown;

        self.write_markdown(f)
    }
}

#[cfg(test)]
impl Block {
    /// Whether every shape in the block is one this crate models, not one an
    /// `Other` variant caught.
    pub(crate) fn is_modeled(&self) -> bool {
        !self.has_unknown()
    }
}

impl Block {
    /// Const constructor for text content, which must be part of your program:
    /// see [`Text::from_static`](crate::Text::from_static). For any other, use
    /// [`text`](Self::text).
    pub const fn const_text(text: &'static str) -> Self {
        Self::Text {
            text: crate::Text::from_static(text),
            citations: None,
            cache_control: None,
        }
    }

    /// Text content.
    pub fn text<T>(text: T) -> Self
    where
        T: Into<crate::Text>,
    {
        Self::Text {
            text: text.into(),
            citations: None,
            cache_control: None,
        }
    }

    /// A [`tool_reference`](Block::ToolReference) block naming a
    /// [`defer_loading`] tool. Return these in a custom tool's
    /// [`tool::Result`] content to implement [custom client-side tool search].
    ///
    /// [`defer_loading`]: crate::tool::CustomMethodDef::defer_loading
    /// [`tool::Result`]: crate::tool::Result
    /// [custom client-side tool search]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/tool-search-tool#custom-tool-search-implementation>
    pub fn tool_reference<T>(tool_name: T) -> Self
    where
        T: Into<Cow<'static, str>>,
    {
        Self::ToolReference {
            tool_name: tool_name.into(),
            cache_control: None,
        }
    }

    /// [`Image`] content block with [`ImageTransformations`]. For the
    /// defaults, an [`Image`] converts into a [`Block`] by itself.
    ///
    /// ```rust
    /// use misanthropic::prompt::message::{Block, Image, OversizedImage};
    ///
    /// let screenshot = Image::from_url("https://example.com/screen.png");
    /// let block = Block::image_with(screenshot, OversizedImage::Error);
    /// ```
    pub fn image_with(
        image: impl Into<Image>,
        transformations: impl Into<ImageTransformations>,
    ) -> Self {
        Self::Image {
            image: image.into(),
            transformations: Some(transformations.into()),
            cache_control: None,
        }
    }

    /// [`Document`] content block, from a [`DocumentSource`] or an uploaded
    /// [`File`]. Use [`document_with_citations`] to enable [`Citation`]s.
    ///
    /// [`Document`]: Block::Document
    /// [`document_with_citations`]: Block::document_with_citations
    /// [`File`]: crate::files::File
    pub fn document<S>(source: S) -> Self
    where
        S: Into<DocumentSource>,
    {
        Self::Document {
            source: source.into(),
            title: None,
            context: None,
            citations: None,
            cache_control: None,
        }
    }

    /// [`Document`] content block with citations enabled, so the model returns
    /// [`Citation`]s referencing it on its response [`Text`] blocks.
    ///
    /// [`Document`]: Block::Document
    /// [`Text`]: Block::Text
    pub fn document_with_citations<S>(source: S) -> Self
    where
        S: Into<DocumentSource>,
    {
        Self::Document {
            source: source.into(),
            title: None,
            context: None,
            citations: Some(CitationsConfig { enabled: true }),
            cache_control: None,
        }
    }

    /// A [`ContainerUpload`](Block::ContainerUpload) block, which gives an
    /// uploaded [file](crate::files) to the [code execution] container.
    ///
    /// [code execution]: crate::tool::ServerMethodDef::code_execution
    pub fn container_upload<F>(file: F) -> Self
    where
        F: Into<FileId>,
    {
        Self::ContainerUpload {
            file_id: file.into(),
            cache_control: None,
        }
    }

    /// An unsigned [`Compaction`](Block::Compaction), as a
    /// [`Compact`](crate::prompt::Compact) edit writes it. (The API makes
    /// these: this is for providers and tests.)
    pub fn compaction(summary: impl Into<Cow<'static, str>>) -> Self {
        Self::Compaction {
            content: Some(summary.into()),
            encrypted_content: None,
            signature: None,
            tool_changes: None,
            cache_control: None,
        }
    }

    /// A [`Fallback`](Block::Fallback), where the model `from` declined and
    /// `to` took over.
    pub fn fallback(
        from: impl Into<crate::model::Model>,
        to: impl Into<crate::model::Model>,
        trigger: super::FallbackTrigger,
    ) -> Self {
        Self::Fallback {
            from: super::FallbackInfo::new(from),
            to: super::FallbackInfo::new(to),
            trigger,
        }
    }

    /// An [`McpToolUse`](Block::McpToolUse): `call`, to a tool of the MCP
    /// server `server_name`. (The API makes these and their results, and the
    /// advisor's: the constructors are for providers and tests.)
    pub fn mcp_tool_use(
        call: tool::Use,
        server_name: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::McpToolUse {
            call,
            server_name: server_name.into(),
        }
    }

    /// An [`McpToolResult`](Block::McpToolResult) for the call
    /// `tool_use_id`, an error or not.
    pub fn mcp_tool_result(
        tool_use_id: impl Into<Cow<'static, str>>,
        content: impl Into<McpToolResultContent>,
        is_error: bool,
    ) -> Self {
        Self::McpToolResult {
            tool_use_id: tool_use_id.into(),
            is_error,
            content: content.into(),
            cache_control: None,
        }
    }

    /// An [`AdvisorToolResult`](Block::AdvisorToolResult) for the call
    /// `tool_use_id`.
    pub fn advisor_tool_result(
        tool_use_id: impl Into<Cow<'static, str>>,
        content: AdvisorToolResultContent,
    ) -> Self {
        Self::AdvisorToolResult {
            tool_use_id: tool_use_id.into(),
            content,
            cache_control: None,
        }
    }

    /// Is a [`Thought`] and also complete (signature is not empty).
    ///
    /// [`Thought`]: Block::Thought
    pub fn is_complete_thought(&self) -> bool {
        matches!(self, Self::Thought { signature, .. } if !signature.is_empty())
    }

    /// Is a server-tool *result* block (the output half of a
    /// [`ServerToolUse`](Self::ServerToolUse), any server tool, or an
    /// [`McpToolUse`](Self::McpToolUse)) — see
    /// [`server_tool_result_id`](Self::server_tool_result_id).
    pub fn is_server_tool_result(&self) -> bool {
        self.server_tool_result_id().is_some()
    }

    /// The call, if it is one the API runs itself: a
    /// [`ServerToolUse`](Self::ServerToolUse) or an
    /// [`McpToolUse`](Self::McpToolUse).
    pub fn server_side_use(&self) -> Option<&tool::Use> {
        match self {
            Self::ServerToolUse { call } | Self::McpToolUse { call, .. } => {
                Some(call)
            }
            _ => None,
        }
    }

    /// The [`ServerToolUse`](Self::ServerToolUse) or
    /// [`McpToolUse`](Self::McpToolUse) id a server-tool result block
    /// answers; `None` for any other block. Exhaustive on purpose: a new
    /// [`Block`] variant fails to compile until it's classified result /
    /// not-result, because turn-order legality (a [`System`](Role::System)
    /// turn may follow an assistant turn ending in one of these; only a
    /// continuation may follow an unanswered use) depends on the answer.
    pub fn server_tool_result_id(&self) -> Option<&str> {
        match self {
            Self::WebSearchToolResult { tool_use_id, .. }
            | Self::WebFetchToolResult { tool_use_id, .. }
            | Self::ToolSearchToolResult { tool_use_id, .. }
            | Self::CodeExecutionToolResult { tool_use_id, .. }
            | Self::BashCodeExecutionToolResult { tool_use_id, .. }
            | Self::TextEditorCodeExecutionToolResult { tool_use_id, .. }
            | Self::McpToolResult { tool_use_id, .. }
            | Self::AdvisorToolResult { tool_use_id, .. } => Some(tool_use_id),
            Self::Text { .. }
            | Self::Thought { .. }
            | Self::RedactedThought { .. }
            | Self::Compaction { .. }
            | Self::Image { .. }
            | Self::Document { .. }
            | Self::SearchResult { .. }
            | Self::ContainerUpload { .. }
            | Self::ToolUse { .. }
            | Self::ToolResult { .. }
            | Self::ServerToolUse { .. }
            | Self::McpToolUse { .. }
            | Self::McpToolListing { .. }
            | Self::ToolReference { .. }
            | Self::BrowserState { .. }
            | Self::Fallback { .. }
            | Self::ToolAddition { .. }
            | Self::ToolRemoval { .. }
            // It may be one, but nothing says so.
            | Self::Other(_) => None,
        }
    }

    /// Whether the block is only shown: text or thinking. What a delta this
    /// crate doesn't know adds to one can be missing, where it would make a
    /// block that is acted on (a call, a summary) wrong.
    pub(crate) fn is_only_shown(&self) -> bool {
        matches!(
            self,
            Self::Text { .. }
                | Self::Thought { .. }
                | Self::RedactedThought { .. }
        )
    }

    /// Whether the block holds anything this crate kept without understanding:
    ///
    /// - it is an [`Other`](Self::Other) block, or a tool result (yours or an
    ///   MCP server's) that holds one of these;
    /// - it is the result of a server tool, with `content` in none of the
    ///   shapes modeled (its `Other`);
    /// - one of its citations is a [`Citation::Other`];
    /// - its caller is a [`Caller::Other`](tool::Caller::Other);
    /// - it offers or withdraws a tool, or is a compaction that quotes such a
    ///   [change](super::ToolChange), in a way or with a tool this crate
    ///   doesn't know. One only kept raw so as not to alter it doesn't count.
    ///
    /// Not covered: a [`FallbackTrigger::Other`], a tool result's
    /// [`Status::Other`](tool::Status::Other), and a `file_type` or
    /// `error_code` new to you, which are plain strings.
    ///
    /// [`FallbackTrigger::Other`]: crate::prompt::FallbackTrigger::Other
    pub fn has_unknown(&self) -> bool {
        self.unknown().is_some()
    }

    /// The first thing [`has_unknown`](Self::has_unknown) means. Exhaustive on
    /// purpose: a block that holds others, or an `Other`, has to look there.
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        use crate::response::unknown::kind_of;

        let content =
            |raw| Some(UnknownError::ToolResult { kind: kind_of(raw) });
        let (content, caller) = match self {
            Self::Other(block) => {
                return Some(UnknownError::Block {
                    kind: block.kind().to_owned(),
                });
            }
            Self::ToolResult { result } => return result.content.unknown(),
            Self::Text { citations, .. } => {
                return citations.iter().flatten().find_map(Citation::unknown);
            }
            Self::ToolUse { call }
            | Self::ServerToolUse { call }
            | Self::McpToolUse { call, .. } => (None, &call.caller),
            Self::McpToolResult { content: c, .. } => {
                return match c {
                    McpToolResultContent::Blocks(blocks) => blocks.unknown(),
                    McpToolResultContent::Other(raw) => content(raw),
                };
            }
            Self::AdvisorToolResult { content: c, .. } => {
                return match c {
                    AdvisorToolResultContent::Other(raw) => content(raw),
                    _ => None,
                };
            }
            Self::Compaction { tool_changes, .. } => {
                return tool_changes
                    .iter()
                    .flatten()
                    .find_map(super::ToolChange::unknown);
            }
            Self::ToolAddition { tool, .. } => return tool.unknown(),
            Self::ToolRemoval { tool, .. } => return tool.unknown(),
            Self::WebSearchToolResult {
                content: c, caller, ..
            } => (
                match c {
                    WebSearchToolResultContent::Other(raw) => content(raw),
                    _ => None,
                },
                caller,
            ),
            Self::WebFetchToolResult {
                content: c, caller, ..
            } => (
                match c {
                    WebFetchToolResultContent::Other(raw) => content(raw),
                    _ => None,
                },
                caller,
            ),
            Self::ToolSearchToolResult {
                content: c, caller, ..
            } => (
                match c {
                    ToolSearchToolResultContent::Other(raw) => content(raw),
                    _ => None,
                },
                caller,
            ),
            Self::CodeExecutionToolResult {
                content: c, caller, ..
            } => (
                match c {
                    CodeExecutionResultContent::Other(raw) => content(raw),
                    _ => None,
                },
                caller,
            ),
            Self::BashCodeExecutionToolResult {
                content: c, caller, ..
            } => (
                match c {
                    BashCodeExecutionResultContent::Other(raw) => content(raw),
                    _ => None,
                },
                caller,
            ),
            Self::TextEditorCodeExecutionToolResult {
                content: c,
                caller,
                ..
            } => (
                match c {
                    TextEditorCodeExecutionResultContent::Other(raw) => {
                        content(raw)
                    }
                    _ => None,
                },
                caller,
            ),
            Self::Thought { .. }
            | Self::RedactedThought { .. }
            | Self::Image { .. }
            | Self::Document { .. }
            | Self::SearchResult { .. }
            | Self::ContainerUpload { .. }
            | Self::ToolReference { .. }
            | Self::Fallback { .. }
            | Self::McpToolListing { .. }
            | Self::BrowserState { .. } => return None,
        };
        content.or_else(|| caller.as_ref()?.unknown())
    }

    /// Merge [`Delta`]s into a [`Block`]. The types must be compatible or this
    /// will return a [`ContentMismatch`] error. In the case of a
    /// [`ToolUse`](Block::ToolUse) block, the deltas, together, must form a
    /// complete json object, or it is a [`DeltaError::Parse`]; its fields join
    /// those of the `input`, which must be an object too, or it is that error
    /// as well. An
    /// [`Other`](Block::Other) block takes any, and keeps them apart (see
    /// [`UnknownBlock::deltas`]).
    pub fn merge_deltas<Ds>(&mut self, deltas: Ds) -> Result<(), DeltaError>
    where
        Ds: IntoIterator<Item = Delta>,
    {
        // Nothing says how they combine, so none is merged or lost.
        if let Self::Other(block) = self {
            block.extend(deltas);
            return Ok(());
        }

        let mut it = deltas.into_iter();

        // Get the first delta so we can try to fold the rest into it.
        let acc: Delta = match it.next() {
            Some(delta) => delta,
            // Empty iterator, nothing to merge.
            None => return Ok(()),
        };

        // Whether a signature completed the thought here, so that it signs
        // what the block already has too. One that came signed is whole.
        let mut signed_here = false;

        // Merge the rest of the deltas into the first one. (there isn't a
        // `try_reduce` method yet)
        let acc: Delta = it.try_fold(acc, |acc, delta| {
            signed_here |= matches!(delta, Delta::Signature { .. });
            acc.merge(delta)
        })?;

        // Apply the merged delta to the block.
        match (self, acc) {
            (Block::Text { text, .. }, Delta::Text { text: delta }) => {
                text.push_str(&delta);
            }
            (
                Block::ToolUse {
                    call: tool::Use { input, .. },
                }
                | Block::ServerToolUse {
                    call: tool::Use { input, .. },
                }
                | Block::McpToolUse {
                    call: tool::Use { input, .. },
                    ..
                },
                Delta::Json { partial_json },
            ) => {
                use serde_json::Value::Object;
                // Parse the partial json as an object and merge it into the
                // input.
                let refused = |input: &_, why: &dyn std::fmt::Display| {
                    DeltaError::Parse {
                        error: format!(
                            "Could not merge partial json `{partial_json}` \
                             into `{input}` because {why}"
                        ),
                    }
                };
                let new = serde_json::from_str(&partial_json)
                    .map_err(|e| refused(input, &e))?;
                match (new, input) {
                    (Object(new), Object(old)) => old.extend(new),
                    (_, input) => {
                        return Err(refused(input, &"both must be objects"));
                    }
                }
            }
            (
                Block::Thought { thought, signature },
                Delta::Thought {
                    thinking: delta_thinking,
                    signature: delta_signature,
                    ..
                },
            ) => {
                if signed_here && !signature.is_empty() {
                    // As for a signature on its own, below.
                    return Err(ContentMismatch {
                        from: Delta::Thought {
                            thinking: delta_thinking,
                            signature: delta_signature,
                            estimated_tokens: None,
                        },
                        to: "Thought",
                    }
                    .into());
                } else if let Some(delta_signature) =
                    delta_signature.clone().filter(|_| signed_here)
                {
                    thought.to_mut().push_str(&delta_thinking);
                    *signature = delta_signature;
                } else if let Some(delta_signature) = delta_signature {
                    cold_path();
                    // This is legal because it's possible to merge a bunch of
                    // deltas outside this function in which case this would be
                    // considered a complete thought. So we re-assign.
                    *thought = delta_thinking;
                    *signature = delta_signature;
                } else {
                    // Normal case, partial thought. Simple append.
                    thought.to_mut().push_str(&delta_thinking);
                }
            }
            // Only an estimate of the tokens: nothing for the block.
            (
                Block::RedactedThought { .. },
                Delta::Thought {
                    thinking,
                    signature: None,
                    ..
                },
            ) if thinking.is_empty() => {}
            (
                Block::RedactedThought { signature },
                Delta::RedactedThought {
                    signature: signature_delta,
                },
            ) => {
                if !signature.is_empty() {
                    // It is not possible to merge signatures because every
                    // signature is already complete. However there is a case
                    // where a block is just created and is empty.
                    return Err(ContentMismatch {
                        from: Delta::RedactedThought {
                            signature: signature_delta,
                        },
                        to: "RedactedThought",
                    }
                    .into());
                }

                // Lhs is empty, so we just assign.
                *signature = signature_delta;
            }
            (
                Block::Thought { signature, .. },
                Delta::Signature {
                    signature: delta_signature,
                },
            ) => {
                if !signature.is_empty() {
                    // It is not possible to merge signatures because every
                    // signature is already complete. However there is a case
                    // where a block is just created and is empty.
                    return Err(ContentMismatch {
                        from: Delta::Signature {
                            signature: delta_signature,
                        },
                        to: "Thought",
                    }
                    .into());
                }

                // Lhs is empty, so we just assign. Thought is now complete.
                *signature = delta_signature;
            }
            // The whole summary arrives in one delta. (On demand, it arrives
            // in the block's start instead.)
            (
                Block::Compaction {
                    content,
                    encrypted_content,
                    ..
                },
                Delta::Compaction {
                    content: delta_content,
                    encrypted_content: delta_encrypted,
                },
            ) if content.is_none() => {
                *content = delta_content;
                *encrypted_content = delta_encrypted;
            }
            // A citations delta appends a single citation to a text block.
            (
                Block::Text { citations, .. },
                Delta::CitationsDelta { citation },
            ) => {
                citations.get_or_insert_with(Vec::new).push(citation);
            }
            (this, acc) => {
                let variant_name = match this {
                    Block::Text { .. } => stringify!(Block::Text),
                    Block::Thought { .. } => stringify!(Block::Thinking),
                    Block::RedactedThought { .. } => {
                        stringify!(Block::RedactedThinking)
                    }
                    Block::Compaction { .. } => stringify!(Block::Compaction),
                    Block::ToolUse { .. } => stringify!(Block::ToolUse),
                    Block::ToolResult { .. } => stringify!(Block::ToolResult),
                    Block::ServerToolUse { .. } => {
                        stringify!(Block::ServerToolUse)
                    }
                    Block::WebSearchToolResult { .. } => {
                        stringify!(Block::WebSearchToolResult)
                    }
                    Block::WebFetchToolResult { .. } => {
                        stringify!(Block::WebFetchToolResult)
                    }
                    Block::ToolSearchToolResult { .. } => {
                        stringify!(Block::ToolSearchToolResult)
                    }
                    Block::CodeExecutionToolResult { .. } => {
                        stringify!(Block::CodeExecutionToolResult)
                    }
                    Block::BashCodeExecutionToolResult { .. } => {
                        stringify!(Block::BashCodeExecutionToolResult)
                    }
                    Block::TextEditorCodeExecutionToolResult { .. } => {
                        stringify!(Block::TextEditorCodeExecutionToolResult)
                    }
                    Block::McpToolUse { .. } => {
                        stringify!(Block::McpToolUse)
                    }
                    Block::McpToolResult { .. } => {
                        stringify!(Block::McpToolResult)
                    }
                    Block::McpToolListing { .. } => {
                        stringify!(Block::McpToolListing)
                    }
                    Block::AdvisorToolResult { .. } => {
                        stringify!(Block::AdvisorToolResult)
                    }
                    Block::BrowserState { .. } => {
                        stringify!(Block::BrowserState)
                    }
                    Block::ToolReference { .. } => {
                        stringify!(Block::ToolReference)
                    }
                    Block::Fallback { .. } => stringify!(Block::Fallback),
                    Block::ToolAddition { .. } => {
                        stringify!(Block::ToolAddition)
                    }
                    Block::ToolRemoval { .. } => stringify!(Block::ToolRemoval),
                    // Took them all, above.
                    Block::Other(_) => stringify!(Block::Other),
                    Block::Image { .. } => stringify!(Block::Image),
                    Block::Document { .. } => stringify!(Block::Document),
                    Block::SearchResult { .. } => {
                        stringify!(Block::SearchResult)
                    }
                    Block::ContainerUpload { .. } => {
                        stringify!(Block::ContainerUpload)
                    }
                };

                return Err(ContentMismatch {
                    from: acc,
                    to: variant_name,
                }
                .into());
            }
        }

        Ok(())
    }

    /// Create a cache breakpoint at this block. See [`Prompt::cache`] for more
    /// information. Returns true if the block was marked, and false if it
    /// takes no marker (see [`cache_with`](Block::cache_with)).
    ///
    /// Uses the default 5-minute ephemeral TTL. For a 1-hour TTL, use
    /// [`cache_1h`](Block::cache_1h).
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    pub fn cache(&mut self) -> bool {
        self.cache_with(CacheControl::ephemeral())
    }

    /// Create a 1-hour cache breakpoint at this block.
    ///
    /// Behaves identically to [`cache`](Block::cache) but uses
    /// [`CacheControl::one_hour`]. See [`Prompt::cache_1h`] for usage.
    ///
    /// [`Prompt::cache_1h`]: crate::Prompt::cache_1h
    pub fn cache_1h(&mut self) -> bool {
        self.cache_with(CacheControl::one_hour())
    }

    /// Create a cache breakpoint at this block with a caller-provided
    /// [`CacheControl`]. Returns true if the block was cached; returns
    /// false for thought blocks (which are automatically cached) and the
    /// others that carry no `cache_control`.
    ///
    /// On a [`ToolResult`](Block::ToolResult), an
    /// [`McpToolResult`](Block::McpToolResult), or a
    /// [`Document`](Block::Document) of [`DocumentChunk`]s, it replaces any
    /// marker inside the content: Anthropic takes one per tool result or
    /// document, on it or on one of its content blocks (see
    /// [`CacheError::Nested`](crate::prompt::CacheError::Nested)). Likewise
    /// the marker of a [`ToolAddition`](Block::ToolAddition)'s definition,
    /// which can't be marked if it is deferred.
    pub fn cache_with(&mut self, cache_control: CacheControl) -> bool {
        if !self.takes_cache() {
            return false;
        }
        // Marked in the JSON it came as. Whether the block takes a marker is
        // the caller's call, so automatic placement never gets here: see
        // `takes_auto_cache`.
        if let Self::Other(block) = self {
            block.cache_with(cache_control);
            return true;
        }
        // These are automatically cached or carry no cache_control.
        // https://docs.anthropic.com/en/docs/build-with-claude/extended-thinking#using-extended-thinking-with-prompt-caching
        let Some(slot) = self.cache_slot_mut() else {
            return false;
        };
        *slot = Some(cache_control);
        self.uncache_content();
        true
    }

    /// Remove the cache breakpoint from this block — on a tool result or a
    /// document, any inside its content too. Returns `true` if a breakpoint was removed.
    pub fn uncache(&mut self) -> bool {
        if let Self::Other(block) = self {
            return block.uncache();
        }
        let inner = self.uncache_content();
        let own = self.cache_slot_mut().and_then(Option::take).is_some();
        own || inner
    }

    /// Whether this can be marked: it has a slot, and isn't a deferred tool.
    pub(crate) fn takes_cache(&self) -> bool {
        self.cache_slot().is_some()
            && !matches!(
                self,
                Self::ToolAddition { tool, .. } if tool.is_deferred()
            )
    }

    /// Remove the markers inside a tool result's or document's content or an
    /// offered tool's definition, returning whether there were any.
    fn uncache_content(&mut self) -> bool {
        let cached = !self.content_cache_controls().is_empty();
        match self {
            Self::ToolAddition { tool, .. } => return tool.uncache(),
            Self::ToolResult { result } => {
                result.content.uncache();
            }
            Self::McpToolResult {
                content: McpToolResultContent::Blocks(content),
                ..
            } => {
                content.uncache();
            }
            Self::Document {
                source:
                    DocumentSource::Content {
                        content: DocumentContent::Chunks(chunks),
                    },
                ..
            } => chunks.iter_mut().for_each(|chunk| {
                chunk.uncache();
            }),
            _ => {}
        }
        cached
    }

    /// This block's cache breakpoint, if it carries one. A tool result's or
    /// a document's may sit on one of its content blocks instead, which
    /// Anthropic reads as its own (probed on `count_tokens`, 2026-09-30 and
    /// 2026-12-23), and an offered tool's in its definition.
    pub fn cache_control(&self) -> Option<&CacheControl> {
        match self.cache_slot()? {
            Some(cache_control) => Some(cache_control),
            None => self
                .content_cache_controls()
                .first()
                .map(|(_, cc)| *cc)
                .or_else(|| self.definition_cache_control()),
        }
    }

    /// The marker in the definition of a [`ToolAddition`](Self::ToolAddition).
    pub(crate) fn definition_cache_control(&self) -> Option<&CacheControl> {
        match self {
            Self::ToolAddition { tool, .. } => tool.cache_control(),
            _ => None,
        }
    }

    /// The markers inside a tool result's or a document's content, by index
    /// of the content block. A document in a tool result has all of its at
    /// its own index.
    pub(crate) fn content_cache_controls(&self) -> Vec<(usize, &CacheControl)> {
        match self {
            Self::ToolResult {
                result: tool::Result { content, .. },
            }
            | Self::McpToolResult {
                content: McpToolResultContent::Blocks(content),
                ..
            } => content
                .iter()
                .enumerate()
                .flat_map(|(i, block)| {
                    let own = block.cache_slot().and_then(Option::as_ref);
                    let inner = block.content_cache_controls();
                    own.into_iter()
                        .chain(inner.into_iter().map(|(_, cc)| cc))
                        .map(move |cc| (i, cc))
                })
                .collect(),
            Self::Document {
                source:
                    DocumentSource::Content {
                        content: DocumentContent::Chunks(chunks),
                    },
                ..
            } => chunks
                .iter()
                .enumerate()
                .filter_map(|(i, chunk)| {
                    Some((i, chunk.cache_slot().as_ref()?))
                })
                .collect(),
            _ => vec![],
        }
    }

    /// Returns true if the block has a `cache_control` breakpoint — on a
    /// tool result or a document, on it or on one of its content blocks. (For
    /// one in the definition of an offered tool, see
    /// [`Self::cache_control`].)
    pub const fn is_cached(&self) -> bool {
        if let Some(Some(_)) = self.cache_slot() {
            return true;
        }
        // Loops, not iterators: this is a `const fn`. Neither can index out of
        // bounds: `i` is checked against the length each time.
        let mut i = 0;
        match self {
            Self::ToolResult {
                result: crate::tool::Result { content, .. },
            }
            | Self::McpToolResult {
                content: McpToolResultContent::Blocks(content),
                ..
            } => {
                let content = content.0.as_slice();
                while i < content.len() {
                    if content[i].is_cached() {
                        return true;
                    }
                    i += 1;
                }
            }
            Self::Document {
                source:
                    DocumentSource::Content {
                        content: DocumentContent::Chunks(chunks),
                    },
                ..
            } => {
                let chunks = chunks.as_slice();
                while i < chunks.len() {
                    if chunks[i].cache_slot().is_some() {
                        return true;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        false
    }

    /// This block's own `cache_control` field, or `None` for a block that
    /// can't carry one (see [`cache_with`](Block::cache_with)).
    pub(crate) const fn cache_slot(&self) -> Option<&Option<CacheControl>> {
        use crate::tool;

        match self {
            Self::Text { cache_control, .. }
            | Self::Compaction { cache_control, .. }
            | Self::Image { cache_control, .. }
            | Self::Document { cache_control, .. }
            | Self::SearchResult {
                result: SearchResult { cache_control, .. },
            }
            | Self::ContainerUpload { cache_control, .. }
            | Self::ToolAddition { cache_control, .. }
            | Self::ToolRemoval { cache_control, .. }
            | Self::WebSearchToolResult { cache_control, .. }
            | Self::WebFetchToolResult { cache_control, .. }
            | Self::ToolSearchToolResult { cache_control, .. }
            | Self::CodeExecutionToolResult { cache_control, .. }
            | Self::BashCodeExecutionToolResult { cache_control, .. }
            | Self::TextEditorCodeExecutionToolResult {
                cache_control, ..
            }
            | Self::AdvisorToolResult { cache_control, .. }
            | Self::ToolReference { cache_control, .. }
            | Self::ToolUse {
                call: tool::Use { cache_control, .. },
            }
            | Self::ToolResult {
                result: tool::Result { cache_control, .. },
            }
            | Self::ServerToolUse {
                call: tool::Use { cache_control, .. },
            }
            | Self::McpToolUse {
                call: tool::Use { cache_control, .. },
                ..
            }
            | Self::BrowserState {
                state: BrowserState { cache_control, .. },
            }
            | Self::McpToolResult { cache_control, .. } => Some(cache_control),
            // A marker it came with counts like any other.
            Self::Other(block) => Some(block.cache_slot()),
            Self::Thought { .. }
            | Self::RedactedThought { .. }
            | Self::McpToolListing { .. }
            | Self::Fallback { .. } => None,
        }
    }

    /// Whether the crate may choose this block for a marker the caller did
    /// not place on it: any that [can be marked](Self::takes_cache) but an
    /// [`Other`](Self::Other), which might not take one.
    pub(crate) fn takes_auto_cache(&self) -> bool {
        !self.is_other() && self.takes_cache()
    }

    /// [`cache_slot`](Block::cache_slot), mutably. `None` for an
    /// [`Other`](Self::Other) block, whose marker is in its JSON too.
    const fn cache_slot_mut(&mut self) -> Option<&mut Option<CacheControl>> {
        use crate::tool;

        match self {
            Self::Text { cache_control, .. }
            | Self::Compaction { cache_control, .. }
            | Self::Image { cache_control, .. }
            | Self::Document { cache_control, .. }
            | Self::SearchResult {
                result: SearchResult { cache_control, .. },
            }
            | Self::ContainerUpload { cache_control, .. }
            | Self::ToolAddition { cache_control, .. }
            | Self::ToolRemoval { cache_control, .. }
            | Self::WebSearchToolResult { cache_control, .. }
            | Self::WebFetchToolResult { cache_control, .. }
            | Self::ToolSearchToolResult { cache_control, .. }
            | Self::CodeExecutionToolResult { cache_control, .. }
            | Self::BashCodeExecutionToolResult { cache_control, .. }
            | Self::TextEditorCodeExecutionToolResult {
                cache_control, ..
            }
            | Self::AdvisorToolResult { cache_control, .. }
            | Self::ToolReference { cache_control, .. }
            | Self::ToolUse {
                call: tool::Use { cache_control, .. },
            }
            | Self::ToolResult {
                result: tool::Result { cache_control, .. },
            }
            | Self::ServerToolUse {
                call: tool::Use { cache_control, .. },
            }
            | Self::McpToolUse {
                call: tool::Use { cache_control, .. },
                ..
            }
            | Self::BrowserState {
                state: BrowserState { cache_control, .. },
            }
            | Self::McpToolResult { cache_control, .. } => Some(cache_control),
            Self::Thought { .. }
            | Self::RedactedThought { .. }
            | Self::McpToolListing { .. }
            | Self::Fallback { .. }
            | Self::Other(_) => None,
        }
    }

    /// Returns the [`tool::Use`] if this is a [`Block::ToolUse`]. See also
    /// [`response::Message::tool_use`].
    pub fn tool_use(&self) -> Option<&crate::tool::Use> {
        match self {
            Self::ToolUse { call, .. } => Some(call),
            _ => None,
        }
    }

    /// Returns the number of bytes in the block's text or data, an image's or
    /// a PDF's in base64. 0 for tool calls, tool results, and everything else
    /// without either; for a URL or a file, the length of the reference.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            Self::Text { text, .. } => text.len(),
            Self::Thought {
                thought: thinking, ..
            } => thinking.len(),
            Self::Compaction { content, .. } => {
                content.as_deref().map_or(0, str::len)
            }
            Self::Image { image, .. } => image.len(),
            Self::Document { source, .. } => source.len(),
            Self::SearchResult { result } => result.len(),
            Self::ContainerUpload { file_id, .. } => file_id.as_str().len(),
            Self::RedactedThought { .. }
            | Self::ToolUse { .. }
            | Self::ToolResult { .. }
            | Self::ServerToolUse { .. }
            | Self::WebSearchToolResult { .. }
            | Self::WebFetchToolResult { .. }
            | Self::ToolSearchToolResult { .. }
            | Self::CodeExecutionToolResult { .. }
            | Self::BashCodeExecutionToolResult { .. }
            | Self::TextEditorCodeExecutionToolResult { .. }
            | Self::AdvisorToolResult { .. }
            | Self::BrowserState { .. }
            | Self::McpToolUse { .. }
            | Self::McpToolResult { .. }
            | Self::McpToolListing { .. }
            | Self::ToolReference { .. }
            | Self::Fallback { .. }
            | Self::ToolAddition { .. }
            | Self::ToolRemoval { .. }
            // What in it is content isn't known.
            | Self::Other(_) => 0,
        }
    }
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for Block {
    /// Returns an iterator over the text as [`pulldown_cmark::Event`]s using
    /// custom [`Options`].
    ///
    /// [`Options`]: crate::markdown::Options
    #[cfg(feature = "markdown")]
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};

        let it: Box<dyn Iterator<Item = Event<'_>> + '_> = match self {
            Self::Text { text, .. } if options.verbatim => {
                Box::new(crate::markdown::verbatim_events(text))
            }
            Self::Text { text, .. } => {
                // We'll parse the inner text as markdown.
                Box::new(pulldown_cmark::Parser::new_ext(text, options.inner))
            }
            Block::Image { image, .. } => {
                // We use Event::Text for images because they are rendered as
                // markdown images with embedded base64 data.
                Box::new([Event::Text(image.to_string().into())].into_iter())
            }
            // Readable: the call's own renderer. Otherwise the block as
            // compact JSON, as before.
            Block::ToolUse { call } if options.readable_tools => {
                call.markdown_events_custom(options)
            }
            Block::ToolUse { .. }
            | Block::ServerToolUse { .. }
            | Block::McpToolUse { .. } => {
                if options.tool_use {
                    Box::new(
                        [
                            Event::Start(Tag::CodeBlock(
                                CodeBlockKind::Fenced("json".into()),
                            )),
                            Event::Text(
                                crate::markdown::json(self, false).into(),
                            ),
                            Event::End(TagEnd::CodeBlock),
                        ]
                        .into_iter(),
                    )
                } else {
                    Box::new(std::iter::empty())
                }
            }
            // Thinking is hidden unless asked for (#171), labelled or not.
            Block::Thought { .. } | Block::RedactedThought { .. }
                if !options.thinking =>
            {
                Box::new(std::iter::empty())
            }
            Block::Thought {
                thought: thinking, ..
            } if options.label_thoughts => {
                let body: Box<dyn Iterator<Item = Event<'_>>> =
                    if options.verbatim {
                        Box::new(crate::markdown::verbatim_events(thinking))
                    } else {
                        Box::new(pulldown_cmark::Parser::new_ext(
                            thinking,
                            options.inner,
                        ))
                    };
                Box::new(
                    crate::markdown::label_events("Thinking", "").chain(body),
                )
            }
            Block::Thought {
                thought: thinking, ..
            } if options.verbatim => {
                Box::new(crate::markdown::verbatim_events(thinking))
            }
            Block::Thought {
                thought: thinking, ..
            } => Box::new(Box::new(pulldown_cmark::Parser::new_ext(
                thinking,
                options.inner,
            ))),
            // Anthropic says to be transparent with the user but I think this
            // is naive. Users do not need to know if a thought was redacted.
            // A `tool_reference` is tool-search plumbing, not user content.
            Block::RedactedThought { .. } if options.label_thoughts => {
                Box::new(crate::markdown::label_events(
                    "Thinking",
                    " (redacted)",
                ))
            }
            // Labelled, as it may be all a message holds.
            Block::ToolAddition { tool, .. } if options.tools => {
                let label = crate::markdown::label_events(
                    "Tool added",
                    format!(" ({tool})"),
                );
                let definition = tool.definition().map(|definition| {
                    [
                        Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(
                            "json".into(),
                        ))),
                        Event::Text(
                            crate::markdown::json(definition, true).into(),
                        ),
                        Event::End(TagEnd::CodeBlock),
                    ]
                });
                Box::new(label.chain(definition.into_iter().flatten()))
            }
            Block::ToolRemoval { tool, .. } if options.tools => {
                Box::new(crate::markdown::label_events(
                    "Tool removed",
                    format!(" ({tool})"),
                ))
            }
            Block::ToolAddition { .. } | Block::ToolRemoval { .. } => {
                Box::new(std::iter::empty())
            }
            // Nor is a handover: which model answered is metadata. An
            // `mcp_tool_listing` repeats definitions.
            Block::RedactedThought { .. }
            | Block::ToolReference { .. }
            | Block::McpToolListing { .. }
            | Block::Fallback { .. } => Box::new(std::iter::empty()),
            // Never rendered, but a transcript says that it is there.
            Block::Other(block) if options.unknown => {
                Box::new(crate::markdown::label_events(
                    "Unknown block",
                    format!(" ({})", block.kind()),
                ))
            }
            Block::Other(_) => Box::new(std::iter::empty()),
            Block::Compaction { .. } if !options.compaction => {
                Box::new(std::iter::empty())
            }
            // Always labelled: a summary is nobody's turn.
            Block::Compaction { content: None, .. } => Box::new(
                crate::markdown::label_events("Compaction", " (no summary)"),
            ),
            Block::Compaction {
                content: Some(summary),
                ..
            } => {
                let body: Box<dyn Iterator<Item = Event<'_>>> =
                    if options.verbatim {
                        Box::new(crate::markdown::verbatim_events(summary))
                    } else {
                        Box::new(pulldown_cmark::Parser::new_ext(
                            summary,
                            options.inner,
                        ))
                    };
                Box::new(
                    crate::markdown::label_events("Compaction", "").chain(body),
                )
            }
            // Readable: the result's own renderer, as for a call
            Block::ToolResult { result } if options.readable_tools => {
                result.markdown_events_custom(options)
            }
            Block::ToolResult { .. }
            | Block::WebSearchToolResult { .. }
            | Block::WebFetchToolResult { .. }
            | Block::ToolSearchToolResult { .. }
            | Block::CodeExecutionToolResult { .. }
            | Block::BashCodeExecutionToolResult { .. }
            | Block::TextEditorCodeExecutionToolResult { .. }
            | Block::McpToolResult { .. }
            | Block::AdvisorToolResult { .. }
            | Block::BrowserState { .. } => {
                if options.tool_results {
                    Box::new(
                        [
                            Event::Start(Tag::CodeBlock(
                                CodeBlockKind::Fenced("json".into()),
                            )),
                            Event::Text(
                                crate::markdown::json(self, false).into(),
                            ),
                            Event::End(TagEnd::CodeBlock),
                        ]
                        .into_iter(),
                    )
                } else {
                    Box::new(std::iter::empty())
                }
            }
            Block::Document { source, .. } => {
                Box::new([Event::Text(source.to_string().into())].into_iter())
            }
            Block::SearchResult { result } => {
                Box::new([Event::Text(result.to_string().into())].into_iter())
            }
            Block::ContainerUpload { file_id, .. } => Box::new(
                [Event::Text(
                    format!("[Container upload (file:{file_id})]").into(),
                )]
                .into_iter(),
            ),
        };

        it
    }
}

impl From<&str> for Block {
    fn from(text: &str) -> Self {
        Self::text(text.to_owned())
    }
}

impl From<String> for Block {
    fn from(text: String) -> Self {
        Self::Text {
            text: text.into(),
            citations: None,
            cache_control: None,
        }
    }
}

impl From<crate::Text> for Block {
    fn from(text: crate::Text) -> Self {
        Self::Text {
            text,
            citations: None,
            cache_control: None,
        }
    }
}

impl From<Cow<'static, str>> for Block {
    fn from(text: Cow<'static, str>) -> Self {
        Self::text(text)
    }
}

impl From<UnknownBlock> for Block {
    fn from(block: UnknownBlock) -> Self {
        Self::Other(block)
    }
}

impl From<Image> for Block {
    fn from(image: Image) -> Self {
        Self::Image {
            image,
            transformations: None,
            cache_control: None,
        }
    }
}

impl From<DocumentSource> for Block {
    fn from(source: DocumentSource) -> Self {
        Self::document(source)
    }
}

impl From<SearchResult> for Block {
    fn from(result: SearchResult) -> Self {
        Self::SearchResult { result }
    }
}

impl From<tool::McpToolListing> for Block {
    fn from(listing: tool::McpToolListing) -> Self {
        Self::McpToolListing { listing }
    }
}

impl From<BrowserState> for Block {
    fn from(state: BrowserState) -> Self {
        Self::BrowserState { state }
    }
}

impl From<tool::Use> for Block {
    fn from(call: tool::Use) -> Self {
        Self::ToolUse { call }
    }
}

impl From<tool::Result> for Block {
    fn from(result: tool::Result) -> Self {
        Self::ToolResult { result }
    }
}

/// Encoded as PNG. If that fails, the image has no data, which the API
/// refuses: use [`Image::encode`] to get the error.
#[cfg(feature = "png")]
impl From<image::RgbaImage> for Block {
    fn from(image: image::RgbaImage) -> Self {
        #[allow(unused_variables)] // for the `e` variable
        Image::encode(MediaType::Png, image)
            // Unwrap can never panic unless the PNG encoding fails, which
            // should really never happen, but no matter what we don't panic.
            .unwrap_or_else(|e| {
                #[cfg(feature = "log")]
                log::error!("Error encoding image: {}", e);
                Image::from_parts(MediaType::Png, String::new().into())
            })
            .into()
    }
}

/// Converted to RGBA and encoded as PNG, as an [`image::RgbaImage`] is.
#[cfg(feature = "png")]
impl From<image::DynamicImage> for Block {
    fn from(image: image::DynamicImage) -> Self {
        image.to_rgba8().into()
    }
}

/// Time-to-live for prompt cache entries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Hash)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum CacheTtl {
    /// Cache for 5 minutes — the default. Equivalent to omitting `ttl`; this
    /// variant exists so an explicit `"5m"` round-trips.
    #[serde(rename = "5m")]
    FiveMinutes,
    /// Cache for 1 hour. A write costs 2x the base input token price.
    #[serde(rename = "1h")]
    OneHour,
}

impl std::fmt::Display for CacheTtl {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            CacheTtl::FiveMinutes => write!(f, "5m"),
            CacheTtl::OneHour => write!(f, "1h"),
        }
    }
}

/// Cache control for prompt caching.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Hash)]
#[serde(tag = "type")]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum CacheControl {
    /// Ephemeral cache. Default TTL is 5 minutes; set `ttl` for longer
    /// durations.
    Ephemeral {
        /// Optional TTL override. When `None`, the default 5-minute cache
        /// is used. Set to [`CacheTtl::OneHour`] for a 1-hour cache at 2x
        /// base input token price.
        #[serde(skip_serializing_if = "Option::is_none")]
        ttl: Option<CacheTtl>,
    },
}

impl Default for CacheControl {
    fn default() -> Self {
        CacheControl::Ephemeral { ttl: None }
    }
}

impl CacheControl {
    /// Create an ephemeral cache control with the default 5-minute TTL.
    pub fn ephemeral() -> Self {
        CacheControl::Ephemeral { ttl: None }
    }

    /// Create an ephemeral cache control with a 1-hour TTL.
    ///
    /// Writing to it costs 2x the base input token price, where the default
    /// 5-minute cache costs 1.25x.
    pub fn one_hour() -> Self {
        CacheControl::Ephemeral {
            ttl: Some(CacheTtl::OneHour),
        }
    }

    /// How long the entry lives: an omitted `ttl` is
    /// [`FiveMinutes`](CacheTtl::FiveMinutes), as on the wire.
    pub fn ttl(&self) -> CacheTtl {
        match self {
            CacheControl::Ephemeral { ttl } => {
                ttl.clone().unwrap_or(CacheTtl::FiveMinutes)
            }
        }
    }
}

/// Configuration to enable citations on a [`Document`] or a
/// [`SearchResult`] block.
///
/// [`Document`]: Block::Document
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CitationsConfig {
    /// Whether citations are enabled. Absent means `false`.
    #[serde(default)]
    pub enabled: bool,
}

/// Media type for PDF [`Document`]s.
///
/// [`Document`]: Block::Document
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum DocumentMediaType {
    /// `application/pdf`
    #[serde(rename = "application/pdf")]
    Pdf,
}

impl std::fmt::Display for DocumentMediaType {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Pdf => write!(f, "application/pdf"),
        }
    }
}

/// Media type for plain text [`Document`]s.
///
/// [`Document`]: Block::Document
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum PlainTextMediaType {
    /// `text/plain`
    #[serde(rename = "text/plain")]
    Plain,
}

impl std::fmt::Display for PlainTextMediaType {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Plain => write!(f, "text/plain"),
        }
    }
}

/// A text chunk of a [`SearchResult`] or custom-content [`DocumentSource`]:
/// the smallest unit a [`Citation`] of either covers. Converts from a string.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "type", rename = "text")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "ContentText",
        transform = crate::json_schema::Tag("text")
    )
)]
#[non_exhaustive]
pub struct ContentText {
    /// The text content of this chunk.
    pub text: Cow<'static, str>,
    /// Kept, but in a [`SearchResult`] it does nothing: the API takes any
    /// number of them there and neither counts nor orders them (probed
    /// 2026-12-23). Mark the [`SearchResult`] itself. In a
    /// [`DocumentChunk`] it is the document's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

impl<T> From<T> for ContentText
where
    T: Into<Cow<'static, str>>,
{
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            cache_control: None,
        }
    }
}

/// A chunk of a custom-content [`DocumentSource`]. Converts from a string, a
/// [`ContentText`] or an [`Image`].
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(rename_all = "snake_case", tag = "type")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum DocumentChunk {
    /// Text, cited as a whole. Built from a string.
    #[non_exhaustive]
    Text {
        /// The text of this chunk.
        text: Cow<'static, str>,
        /// The document's marker, which may stand here instead: see
        /// [`Block::cache_with`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    /// An image. The model sees it but cannot cite it; it still counts in
    /// the block indices of [`Citation::ContentBlockLocation`]. Built from
    /// an [`Image`].
    #[non_exhaustive]
    Image {
        /// The image.
        #[serde(rename = "source")]
        image: Image,
        /// What the API may do to the image before the model sees it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transformations: Option<ImageTransformations>,
        /// The document's marker, which may stand here instead: see
        /// [`Block::cache_with`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
}

impl DocumentChunk {
    /// Returns the number of bytes in the chunk. See [`Block::len`].
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            Self::Text { text, .. } => text.len(),
            Self::Image { image, .. } => image.len(),
        }
    }

    /// The marker on this chunk, which is the document's.
    const fn cache_slot(&self) -> &Option<CacheControl> {
        match self {
            Self::Text { cache_control, .. }
            | Self::Image { cache_control, .. } => cache_control,
        }
    }

    /// Take the marker off, returning it.
    fn uncache(&mut self) -> Option<CacheControl> {
        match self {
            Self::Text { cache_control, .. }
            | Self::Image { cache_control, .. } => cache_control.take(),
        }
    }
}

impl<T> From<T> for DocumentChunk
where
    T: Into<ContentText>,
{
    fn from(text: T) -> Self {
        let ContentText {
            text,
            cache_control,
        } = text.into();
        Self::Text {
            text,
            cache_control,
        }
    }
}

impl From<Image> for DocumentChunk {
    fn from(image: Image) -> Self {
        Self::Image {
            image,
            transformations: None,
            cache_control: None,
        }
    }
}

/// A [search result] of your own for the model to cite, as it cites web
/// search results: a [`Block::SearchResult`], in a user message or as the
/// only kind of block in a [`tool::Result`].
///
/// ```rust
/// use misanthropic::prompt::message::SearchResult;
///
/// let result = SearchResult::new(
///     "kb://article-1234",
///     "Rate limits",
///     ["1000 requests per hour.", "10000 on the premium tier."],
/// )
/// .with_citations();
/// ```
///
/// [search result]: <https://platform.claude.com/docs/en/build-with-claude/search-results>
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SearchResult {
    /// Where the content came from: a URL, or any stable identifier.
    pub source: Cow<'static, str>,
    /// A descriptive title.
    pub title: Cow<'static, str>,
    /// The content. Each chunk is cited as a whole, so smaller chunks give
    /// finer [`Citation::SearchResultLocation`]s.
    pub content: Vec<ContentText>,
    /// Enable citations, off by default. The API refuses a request whose
    /// search results don't all agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citations: Option<CitationsConfig>,
    /// Use prompt caching. See [`Block::cache`] for more information.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

impl SearchResult {
    /// A search result, without citations.
    pub fn new<S, T, C>(source: S, title: T, content: C) -> Self
    where
        S: Into<Cow<'static, str>>,
        T: Into<Cow<'static, str>>,
        C: IntoIterator,
        C::Item: Into<ContentText>,
    {
        Self {
            source: source.into(),
            title: title.into(),
            content: content.into_iter().map(Into::into).collect(),
            citations: None,
            cache_control: None,
        }
    }

    /// Have the model return [`Citation::SearchResultLocation`]s for what it
    /// takes from this result.
    pub fn with_citations(mut self) -> Self {
        self.citations = Some(CitationsConfig { enabled: true });
        self
    }

    /// Returns the number of bytes in the content.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.content.iter().map(|chunk| chunk.text.len()).sum()
    }
}

impl std::fmt::Display for SearchResult {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "[Search result: {} ({})]", self.title, self.source)
    }
}

/// Content of a custom-content [`DocumentSource`]: one string, or
/// [`DocumentChunk`]s that each can be cited. The API cites a string as a
/// single chunk. Converts from a string, or a `Vec` or array of chunks;
/// collect any other iterator.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum DocumentContent {
    /// The whole content as one string.
    Text(Cow<'static, str>),
    /// Chunks of text, citable one by one, and images.
    Chunks(Vec<DocumentChunk>),
}

impl From<&'static str> for DocumentContent {
    fn from(text: &'static str) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for DocumentContent {
    fn from(text: String) -> Self {
        Self::Text(text.into())
    }
}

impl<T> From<Vec<T>> for DocumentContent
where
    T: Into<DocumentChunk>,
{
    fn from(chunks: Vec<T>) -> Self {
        chunks.into_iter().collect()
    }
}

impl<T, const N: usize> From<[T; N]> for DocumentContent
where
    T: Into<DocumentChunk>,
{
    fn from(chunks: [T; N]) -> Self {
        chunks.into_iter().collect()
    }
}

/// [`Chunks`](DocumentContent::Chunks): strings, [`ContentText`]s,
/// [`Image`]s or [`DocumentChunk`]s.
impl<T> FromIterator<T> for DocumentContent
where
    T: Into<DocumentChunk>,
{
    fn from_iter<I>(chunks: I) -> Self
    where
        I: IntoIterator<Item = T>,
    {
        Self::Chunks(chunks.into_iter().map(Into::into).collect())
    }
}

impl DocumentContent {
    /// Returns the number of bytes in the content. See [`Block::len`].
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Chunks(chunks) => chunks.iter().map(DocumentChunk::len).sum(),
        }
    }
}

/// Source of a [`Document`] content block. Analogous to [`Image`] for image
/// content.
///
/// [`Document`]: Block::Document
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(rename_all = "snake_case", tag = "type")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum DocumentSource {
    /// Base64-encoded document (PDF).
    Base64 {
        /// Document encoding format.
        media_type: DocumentMediaType,
        /// Base64-encoded document data.
        data: Cow<'static, str>,
    },
    /// URL to a hosted document.
    Url {
        /// The URL.
        url: Cow<'static, str>,
    },
    /// Plain text document (auto-chunked into sentences for citations).
    #[serde(rename = "text")]
    PlainText {
        /// Always `text/plain`.
        media_type: PlainTextMediaType,
        /// The plain text content.
        data: Cow<'static, str>,
    },
    /// Custom content blocks (the caller controls citation granularity).
    Content {
        /// The content.
        content: DocumentContent,
    },
    /// Reference to a PDF or plain text file uploaded with the
    /// [Files API](crate::files).
    File {
        /// The uploaded file.
        file_id: FileId,
    },
}

impl DocumentSource {
    /// Create a base64-encoded PDF document source.
    pub fn from_base64(data: impl Into<Cow<'static, str>>) -> Self {
        Self::Base64 {
            media_type: DocumentMediaType::Pdf,
            data: data.into(),
        }
    }

    /// Create a URL document source.
    pub fn from_url(url: impl Into<Cow<'static, str>>) -> Self {
        Self::Url { url: url.into() }
    }

    /// Create a plain text document source.
    pub fn from_text(data: impl Into<Cow<'static, str>>) -> Self {
        Self::PlainText {
            media_type: PlainTextMediaType::Plain,
            data: data.into(),
        }
    }

    /// Create a custom content document source from a string, or from chunks:
    /// strings, [`Image`]s or [`DocumentChunk`]s.
    pub fn from_content(content: impl Into<DocumentContent>) -> Self {
        Self::Content {
            content: content.into(),
        }
    }

    /// Create a [Files API](crate::files) reference document source.
    pub fn from_file_id(id: impl Into<FileId>) -> Self {
        Self::File { file_id: id.into() }
    }

    /// Create a PDF document source from the bytes of the PDF, encoding them.
    /// If they are something else, the API will reject it.
    pub fn from_pdf(data: impl AsRef<[u8]>) -> Self {
        Self::from_base64(general_purpose::STANDARD.encode(data))
    }

    /// Read a file, base64-encode it, and create a PDF document source.
    pub fn from_file(
        path: impl AsRef<std::path::Path>,
    ) -> std::io::Result<Self> {
        std::fs::read(path).map(Self::from_pdf)
    }

    /// Returns the byte length of the source data.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            Self::Base64 { data, .. } | Self::PlainText { data, .. } => {
                data.len()
            }
            Self::Url { url } => url.len(),
            Self::Content { content } => content.len(),
            Self::File { file_id } => file_id.as_str().len(),
        }
    }
}

impl std::fmt::Display for DocumentSource {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Base64 { media_type, .. } => {
                write!(f, "[Document ({media_type})]")
            }
            Self::Url { url } => {
                write!(f, "[Document ({url})]")
            }
            Self::PlainText { .. } => {
                write!(f, "[Document (text/plain)]")
            }
            Self::Content {
                content: DocumentContent::Text(_),
            } => {
                write!(f, "[Document (text)]")
            }
            Self::Content {
                content: DocumentContent::Chunks(chunks),
            } => {
                write!(f, "[Document ({} blocks)]", chunks.len())
            }
            Self::File { file_id } => {
                write!(f, "[Document (file:{file_id})]")
            }
        }
    }
}

/// Image content [`Block`] of a [`Message`].
#[derive(Clone, Debug, Serialize, Deserialize, derive_more::Display, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(rename_all = "snake_case")]
#[serde(tag = "type")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Image {
    /// Base64 encoded image data. When displayed, it will be rendered as a
    /// markdown image with embedded data.
    #[display("![Image](data:{media_type};base64,{data})")]
    Base64 {
        /// Image encoding format.
        media_type: MediaType,
        /// Base64 encoded compressed image data.
        data: Cow<'static, str>,
    },
    /// URL to a hosted image. Anthropic fetches it server-side; the crate never
    /// downloads it. When displayed, rendered as a markdown image to the URL.
    #[display("![Image]({url})")]
    Url {
        /// The image URL.
        url: Cow<'static, str>,
    },
    /// Reference to an image uploaded with the [Files API](crate::files).
    #[display("[Image (file:{file_id})]")]
    File {
        /// The uploaded file.
        file_id: FileId,
    },
}

impl Image {
    /// From raw parts. The data is expected to be base64 encoded compressed
    /// image data or the API will reject it.
    pub fn from_parts(media_type: MediaType, data: Cow<'static, str>) -> Self {
        Self::Base64 { media_type, data }
    }

    /// From a URL to a hosted image. Anthropic fetches it server-side; the
    /// crate never downloads it.
    pub fn from_url(url: impl Into<Cow<'static, str>>) -> Self {
        Self::Url { url: url.into() }
    }

    /// From an image uploaded with the [Files API](crate::files).
    pub fn from_file_id(id: impl Into<FileId>) -> Self {
        Self::File { file_id: id.into() }
    }

    /// Encode from compressed image data (not base64 encoded). This cannot fail
    /// but if the data is invalid, the API will reject it.
    pub fn from_compressed<D>(format: MediaType, data: D) -> Self
    where
        D: AsRef<[u8]>,
    {
        let data: &[u8] = data.as_ref();
        let encoder = general_purpose::STANDARD;

        Self::Base64 {
            media_type: format,
            data: encoder.encode(data).into(),
        }
    }

    /// Encode an [`Image`] from any type that can be converted into an
    /// [`image::RgbaImage`].
    ///
    /// A JPEG has no alpha channel: what is transparent is shown on white, and
    /// the quality is the `image` crate's default. For any other, encode it
    /// yourself, for [`Self::from_compressed`].
    ///
    /// # Errors
    /// [`image::ImageError`] if the format's own feature (`jpeg`, `png`, `gif`
    /// or `webp`) is off.
    #[cfg(feature = "image")]
    pub fn encode<I>(
        format: MediaType,
        image: I,
    ) -> Result<Self, image::ImageError>
    where
        I: Into<image::RgbaImage>,
    {
        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut rgba: image::RgbaImage = image.into();
        if let MediaType::Jpeg = format {
            rgba.pixels_mut().for_each(show_on_white);
            image::DynamicImage::ImageRgba8(rgba)
                .to_rgb8()
                .write_to(&mut cursor, format.into())?;
        } else {
            rgba.write_to(&mut cursor, format.into())?;
        }
        Ok(Self::from_compressed(format, cursor.into_inner()))
    }

    /// Decode the image data into an [`image::RgbaImage`]. The format needs
    /// its own feature (`jpeg`, `png`, `gif` or `webp`).
    ///
    /// # Note:
    /// - There is also a [`TryInto`] implementation for this.
    #[cfg(feature = "image")]
    pub fn decode(&self) -> Result<image::RgbaImage, ImageDecodeError> {
        match self {
            Self::Base64 { data, .. } => {
                let data = general_purpose::STANDARD
                    .decode(data.as_bytes())
                    .map_err(Base64Error)?;
                Ok(image::load_from_memory(&data)?.to_rgba8())
            }
            Self::Url { .. } => Err(ImageDecodeError::Url),
            Self::File { .. } => Err(ImageDecodeError::File),
        }
    }

    /// Returns the number of bytes in the image data (base64 encoded), or in
    /// the URL or file id. For the actual image size, call `decode` (with the
    /// `image` feature).
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            Self::Base64 { data, .. } => data.len(),
            Self::Url { url } => url.len(),
            Self::File { file_id } => file_id.as_str().len(),
        }
    }
}

/// Make `pixel` opaque, as it looks on a white background.
#[cfg(feature = "image")]
fn show_on_white(pixel: &mut image::Rgba<u8>) {
    let image::Rgba([colors @ .., alpha]) = pixel;
    let opacity = u32::from(*alpha);
    for color in colors {
        let blend = u32::from(*color) * opacity + 255 * (255 - opacity);
        // At most 255: a mean of two such numbers.
        *color = u8::try_from((blend + 127) / 255).unwrap_or(u8::MAX);
    }
    *alpha = u8::MAX;
}

/// What the API may do to an [`Image`] before the model sees it, set with
/// [`Block::image_with`]. An omitted setting keeps its default.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ImageTransformations {
    /// What to do with an image over the model's maximum size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oversized_image: Option<OversizedImage>,
}

impl From<OversizedImage> for ImageTransformations {
    fn from(oversized_image: OversizedImage) -> Self {
        Self {
            oversized_image: Some(oversized_image),
        }
    }
}

/// What the API does with an [`Image`] over the model's [maximum size].
///
/// [maximum size]: <https://platform.claude.com/docs/en/build-with-claude/vision#evaluate-image-size>
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq, Eq))]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum OversizedImage {
    /// Scale it down to fit, without telling you: the default.
    Downsize,
    /// Refuse the request with a `400` that names the largest size that
    /// fits, so that [coordinates] always refer to the image you sent.
    ///
    /// [coordinates]: <https://platform.claude.com/docs/en/build-with-claude/vision-coordinates>
    Error,
}

/// What is wrong with the base64 of an [`Image`]. Its text says; the `base64`
/// crate's own error is not part of the API.
#[cfg(feature = "image")]
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(transparent)]
pub struct Base64Error(base64::DecodeError);

/// Errors that can occur when decoding an [`Image`].
#[cfg(feature = "image")]
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ImageDecodeError {
    /// Invalid base64 encoding.
    #[error("Base64 decode error: {0}")]
    Base64(#[from] Base64Error),
    /// Invalid image data.
    #[error("Image decode error: {0}")]
    Image(#[from] image::ImageError),
    /// The source is a URL, not embedded data — fetch the URL yourself first.
    #[error("cannot decode a URL image source; fetch the URL first")]
    Url,
    /// The source is an uploaded [file](crate::files), not embedded data.
    /// An uploaded file cannot be downloaded again.
    #[error("cannot decode an image source that refers to an uploaded file")]
    File,
}

#[cfg(feature = "image")]
impl TryInto<image::RgbaImage> for Image {
    type Error = ImageDecodeError;

    /// An [`Image`] can be decoded into an [`image::RgbaImage`] if it is valid
    /// base64 encoded compressed image data and the image format is supported.
    fn try_into(self) -> Result<image::RgbaImage, Self::Error> {
        self.decode()
    }
}

/// Encoding format for [`Image`]s.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum MediaType {
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/gif")]
    Gif,
    #[serde(rename = "image/webp")]
    Webp,
}

impl MediaType {
    /// Supported [`MediaType`]s.
    pub const SUPPORTED: &'static [Self] =
        &[Self::Jpeg, Self::Png, Self::Gif, Self::Webp];

    /// Extensions supported by the [`MediaType`].
    pub const fn exts(&self) -> &'static [&'static str] {
        match self {
            Self::Jpeg => &["jpeg", "jpg"],
            Self::Png => &["png"],
            Self::Gif => &["gif"],
            Self::Webp => &["webp"],
        }
    }

    /// Returns true if `filename` has a supported extension.
    pub fn is_supported(filename: &str) -> bool {
        Self::detect(filename).is_some()
    }

    /// Detects the [`MediaType`] from the `filename` extension, in upper or
    /// lower case.
    pub fn detect(filename: &str) -> Option<Self> {
        let ext = std::path::Path::new(filename).extension()?;
        Self::SUPPORTED
            .iter()
            .find(|mt| mt.exts().iter().any(|e| ext.eq_ignore_ascii_case(e)))
            .copied()
    }
}

impl std::fmt::Display for MediaType {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        // Use serde to get the string representation. Can't panic: every
        // variant is a unit one, which serializes to its name.
        write!(
            f,
            "{}",
            serde_json::to_string(self).unwrap().trim_matches('"')
        )
    }
}

#[cfg(feature = "image")]
impl From<MediaType> for image::ImageFormat {
    /// A [`MediaType`] can always be converted into an [`image::ImageFormat`].
    fn from(value: MediaType) -> image::ImageFormat {
        match value {
            MediaType::Jpeg => image::ImageFormat::Jpeg,
            MediaType::Png => image::ImageFormat::Png,
            MediaType::Gif => image::ImageFormat::Gif,
            MediaType::Webp => image::ImageFormat::WebP,
        }
    }
}

/// An [`ImageFormat`] is unsupported. See [`MediaType`] for supported formats.
///
/// [`ImageFormat`]: image::ImageFormat
#[cfg(feature = "image")]
#[derive(Debug, thiserror::Error)]
#[error("Unsupported image format: {0:?}")]
pub struct UnsupportedImageFormat(image::ImageFormat);

#[cfg(feature = "image")]
impl TryFrom<image::ImageFormat> for MediaType {
    type Error = UnsupportedImageFormat;

    /// JPEG, PNG, GIF and WebP convert, whether or not the feature for the
    /// format is enabled. Any other is an [`UnsupportedImageFormat`] error.
    fn try_from(value: image::ImageFormat) -> Result<Self, Self::Error> {
        match value {
            image::ImageFormat::Jpeg => Ok(Self::Jpeg),
            image::ImageFormat::Png => Ok(Self::Png),
            image::ImageFormat::Gif => Ok(Self::Gif),
            image::ImageFormat::WebP => Ok(Self::Webp),
            _ => Err(UnsupportedImageFormat(value)),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #[cfg(feature = "markdown")]
    use crate::markdown::ToMarkdown;
    use crate::stream::{Delta, DeltaError};

    use super::*;

    fn thoughts() -> [(Thought, Block); 3] {
        [
            (
                Thought::Thinking {
                    thought: "Weighed it.".into(),
                    signature: "EqQB".into(),
                },
                Block::Thought {
                    thought: "Weighed it.".into(),
                    signature: "EqQB".into(),
                },
            ),
            (
                Thought::Thinking {
                    thought: "A local model's own.".into(),
                    signature: "".into(),
                },
                Block::Thought {
                    thought: "A local model's own.".into(),
                    signature: "".into(),
                },
            ),
            (
                Thought::Redacted {
                    signature: "EmwK".into(),
                },
                Block::RedactedThought {
                    signature: "EmwK".into(),
                },
            ),
        ]
    }

    /// A `Thought` is its block on the wire, byte for byte, so a stored
    /// one goes back into a conversation as the block the API signed
    #[test]
    fn a_thought_is_its_block_on_the_wire() {
        for (thought, block) in thoughts() {
            let wire = serde_json::to_string(&block).unwrap();
            assert_eq!(serde_json::to_string(&thought).unwrap(), wire);
            let read: Thought = serde_json::from_str(&wire).unwrap();
            assert_eq!(read, thought);
            assert_eq!(Block::from(thought.clone()), block);
            assert_eq!(Thought::try_from(block).unwrap(), thought);
        }
        let text = Block::text("Not a thought.");
        assert_eq!(Thought::try_from(text.clone()).unwrap_err(), text);
        assert!(
            serde_json::from_str::<Thought>(
                &serde_json::to_string(&Block::text("Not a thought.")).unwrap()
            )
            .is_err()
        );
    }

    #[test]
    fn content_yields_its_thoughts_in_order() {
        let [(first, a), (_, _), (third, c)] = thoughts();
        let content = Content(vec![a, Block::text("between"), c]);
        let found: Vec<Thought> = content.thoughts().collect();
        assert_eq!(found, [first, third]);
        assert_eq!(found[0].text(), Some("Weighed it."));
        assert_eq!(found[1].text(), None);
    }

    /// Unlike `Block`, whose tool results hold `Content`, a `Thought` does
    /// not recurse, and it is marked inline: its schema carries no `$ref`
    /// under any settings, `schema-inline` or not
    #[cfg(feature = "json-schema")]
    #[test]
    fn a_thoughts_schema_inlines() {
        let schema = crate::prompt::output::schema_for::<Vec<Thought>>();
        assert!(!crate::prompt::output::contains_ref(&schema), "{schema}");
        let plain =
            serde_json::to_value(schemars::schema_for!(Vec<Thought>)).unwrap();
        assert!(!crate::prompt::output::contains_ref(&plain), "{plain}");
    }

    /// `Model` and its `Id` inline too, for the same records
    #[cfg(feature = "json-schema")]
    #[test]
    fn a_models_schema_inlines() {
        let plain =
            serde_json::to_value(schemars::schema_for!(crate::Model)).unwrap();
        assert!(!crate::prompt::output::contains_ref(&plain), "{plain}");
    }

    /// One of every [`Block`] variant — result kinds as both success and
    /// failure — for tests that must handle them all. Server-tool blocks are
    /// the captured fixtures.
    pub(crate) fn every_block() -> Vec<Block> {
        let synthetic = [
            json!({"type": "connector_text", "connector_text": "Hi."}),
            json!({ "type": "text", "text": "<thinking>hmm</thinking>Hi!" }),
            json!({ "type": "thinking", "thinking": "hmm", "signature": "s" }),
            json!({ "type": "redacted_thinking", "data": "r" }),
            json!({ "type": "compaction", "content": null }),
            json!({ "type": "image", "source": {
                "type": "base64", "media_type": "image/png", "data": "AAAA"
            }}),
            json!({ "type": "image", "source": {
                "type": "url", "url": "https://example.com/a.png"
            }}),
            json!({ "type": "tool_use", "id": "toolu_1", "name": "python",
                "input": { "script": "print(1)" } }),
            json!({ "type": "tool_result", "tool_use_id": "toolu_1",
                "content": "1" }),
            json!({ "type": "tool_result", "tool_use_id": "toolu_1",
                "content": "Traceback", "is_error": true }),
            json!({ "type": "document", "source": {
                "type": "text", "media_type": "text/plain", "data": "A doc."
            }}),
            json!({ "type": "bash_code_execution_tool_result",
                "tool_use_id": "srvtoolu_1",
                "content": { "type": "bash_code_execution_result",
                    "stdout": "", "stderr": "boom", "return_code": 1,
                    "content": [] } }),
            json!({ "type": "bash_code_execution_tool_result",
                "tool_use_id": "srvtoolu_1",
                "content": { "type": "bash_code_execution_tool_result_error",
                    "error_code": "unavailable" } }),
            json!({ "type": "search_result", "source": "kb://1",
                "title": "Facts", "content": [
                    { "type": "text", "text": "A chunk." }] }),
            json!({ "type": "container_upload", "file_id": "file_123" }),
            json!({ "type": "fallback",
                "from": { "model": "claude-fable-5" },
                "to": { "model": "claude-opus-4-8" },
                "trigger": { "type": "refusal", "category": "cyber" } }),
            json!({ "type": "tool_addition", "tool": {
                "type": "tool_definition", "definition": {
                    "name": "ping", "description": "Ping it.",
                    "input_schema": { "type": "object" } } } }),
            json!({ "type": "tool_addition", "tool": {
                "type": "tool_reference", "name": "ping" } }),
            json!({ "type": "tool_removal", "tool": {
                "type": "tool_reference", "name": "ping" } }),
            json!({ "type": "browser_state", "tabs": [{
                "tab_id": "tab-1", "title": "A page", "active": true,
                "url": "https://example.com/" }] }),
        ]
        .into_iter()
        .map(|value| serde_json::from_value(value).unwrap());
        let fixtures = [
            include_str!("../../test/data/context/compaction.json"),
            include_str!("../../test/data/server_tools/server_tool_use.json"),
            include_str!(
                "../../test/data/server_tools/web_search_result.json"
            ),
            include_str!("../../test/data/server_tools/web_search_error.json"),
            include_str!("../../test/data/server_tools/web_fetch_result.json"),
            include_str!("../../test/data/server_tools/web_fetch_error.json"),
            include_str!(
                "../../test/data/server_tools/tool_search_result.json"
            ),
            include_str!("../../test/data/server_tools/tool_search_error.json"),
            include_str!("../../test/data/server_tools/tool_reference.json"),
            include_str!(
                "../../test/data/server_tools/code_execution_result.json"
            ),
            include_str!(
                "../../test/data/server_tools/bash_code_execution_result.json"
            ),
            include_str!(
                "../../test/data/server_tools/text_editor_code_execution_view_result.json"
            ),
            include_str!(
                "../../test/data/server_tools/text_editor_code_execution_error.json"
            ),
            include_str!("../../test/data/server_tools/advisor_result.json"),
            include_str!("../../test/data/server_tools/advisor_error.json"),
            include_str!("../../test/data/server_tools/computer_tool_use.json"),
            include_str!("../../test/data/server_tools/mcp_tool_use.json"),
            include_str!("../../test/data/server_tools/mcp_tool_result.json"),
            include_str!(
                "../../test/data/server_tools/mcp_tool_result_error.json"
            ),
            include_str!("../../test/data/server_tools/mcp_tool_listing.json"),
        ]
        .into_iter()
        .map(|json| serde_json::from_str(json).unwrap());
        synthetic.chain(fixtures).collect()
    }

    /// So that a new variant can't miss the tests that go by it.
    #[test]
    fn every_block_is_of_every_kind() {
        use strum::IntoEnumIterator;

        let blocks = every_block();
        for kind in BlockKind::iter() {
            assert!(
                blocks.iter().any(|block| BlockKind::from(block) == kind),
                "{kind:?}"
            );
        }
    }

    use serde_json::json;

    #[test]
    fn every_block_caches_consistently() {
        for mut block in every_block() {
            let cacheable = block.cache();
            assert_eq!(block.is_cached(), cacheable, "{block:?}");
            if cacheable {
                assert!(block.uncache());
                assert!(!block.uncache(), "already uncached: {block:?}");
                assert!(block.cache_1h());
            } else {
                assert!(!block.uncache());
                assert!(!block.cache_1h());
            }
            assert_eq!(
                block.tool_use().is_some(),
                matches!(block, Block::ToolUse { .. })
            );
            let _ = block.len();
        }
    }

    /// Where a compaction block may stand, as the API has it (probed on
    /// `count_tokens`, 2026-12-23).
    #[test]
    fn a_compaction_block_relaxes_turn_order() {
        use crate::Prompt;

        let summary: Block = serde_json::from_str(include_str!(
            "../../test/data/context/compaction.json"
        ))
        .unwrap();
        let alone = || Message::from((Role::Assistant, summary.clone()));
        let after_text = || {
            Message::from((
                Role::Assistant,
                vec![Block::text("Hm."), summary.clone()],
            ))
        };
        let user = || Message::from((Role::User, "Hi"));
        let assistant = || Message::from((Role::Assistant, "Hello."));
        let system = || Message::from((Role::System, "Be brief."));

        for (turns, legal) in [
            (vec![alone(), user()], true),
            // The reply that came while the summary was being written.
            (vec![alone(), assistant(), user()], true),
            (vec![alone(), system()], true),
            (vec![user(), alone(), assistant()], true),
            (vec![after_text(), user()], true),
            (vec![user(), after_text(), system()], false),
            (vec![user(), assistant(), system()], false),
            (vec![user(), assistant(), assistant()], false),
            (vec![assistant(), user()], false),
        ] {
            let checked = Prompt::default().messages(turns.clone());
            assert_eq!(checked.is_ok(), legal, "{turns:?}");
            let pushed = turns
                .into_iter()
                .try_fold(Prompt::default(), Prompt::add_message);
            assert_eq!(pushed.is_ok(), legal);
        }
    }

    #[test]
    fn compaction_summary_is_the_latest() {
        let block = |content: Option<&'static str>| Block::Compaction {
            content: content.map(Into::into),
            encrypted_content: None,
            signature: None,
            tool_changes: None,
            cache_control: None,
        };
        let content = |blocks: Vec<Block>| Content::from(blocks);
        assert_eq!(content(vec!["a".into()]).compaction_summary(), None);
        assert_eq!(content(vec![block(None)]).compaction_summary(), None);
        assert_eq!(
            content(vec![block(Some("a")), block(Some("b")), "c".into()])
                .compaction_summary(),
            Some("b")
        );
        assert_eq!(block(Some("abc")).len(), 3);
        assert_eq!(block(None).len(), 0);
    }

    /// The whole summary is one delta: a second does not append.
    #[test]
    fn a_compaction_block_takes_one_delta() {
        let mut block: Block =
            serde_json::from_value(json!({ "type": "compaction" })).unwrap();
        let delta = || Delta::Compaction {
            content: Some("Lamps.".into()),
            encrypted_content: Some("x".into()),
        };
        block.merge_deltas([delta()]).unwrap();
        assert!(matches!(
            &block,
            Block::Compaction { content: Some(c), encrypted_content: Some(e), .. }
                if c == "Lamps." && e == "x"
        ));
        assert!(block.merge_deltas([delta()]).is_err());
        assert!(delta().merge(delta()).is_err());
    }

    #[test]
    fn merge_deltas_names_the_mismatched_block() {
        // An unknown block keeps any delta.
        for mut block in every_block().into_iter().filter(|b| !b.is_other()) {
            // A delta no variant accepts from this block: text for all but
            // text itself, which refuses a signature.
            let delta = match block {
                Block::Text { .. } => Delta::Signature {
                    signature: "s".into(),
                },
                _ => Delta::Text { text: "x".into() },
            };
            match block.merge_deltas([delta]) {
                Err(DeltaError::ContentMismatch { error }) => {
                    assert!(error.to.starts_with("Block::"), "{}", error.to);
                }
                other => panic!("expected a mismatch, got {other:?}"),
            }
        }
    }

    #[test]
    fn merge_deltas_applies_each_kind() {
        let mut text = Block::text("a");
        text.merge_deltas([]).unwrap();
        text.merge_deltas([
            Delta::Text { text: "b".into() },
            Delta::Text { text: "c".into() },
        ])
        .unwrap();
        assert!(matches!(&text, Block::Text { text, .. } if text == "abc"));

        // A citation lands on the text block.
        let citation: crate::prompt::Citation = serde_json::from_value(json!({
            "type": "char_location", "cited_text": "a", "document_index": 0,
            "document_title": null, "start_char_index": 0, "end_char_index": 1
        }))
        .unwrap();
        text.merge_deltas([Delta::CitationsDelta { citation }])
            .unwrap();
        assert!(matches!(
            &text,
            Block::Text { citations: Some(c), .. } if c.len() == 1
        ));

        // Json merges into a server tool's input; bad json is a parse error.
        let mut server: Block = serde_json::from_str(include_str!(
            "../../test/data/server_tools/server_tool_use.json"
        ))
        .unwrap();
        server
            .merge_deltas([Delta::Json {
                partial_json: r#"{"extra":1}"#.into(),
            }])
            .unwrap();
        let Block::ServerToolUse { call } = &server else {
            unreachable!()
        };
        assert_eq!(call.input["extra"], 1);
        assert!(matches!(
            server.merge_deltas([Delta::Json {
                partial_json: "{".into()
            }]),
            Err(DeltaError::Parse { .. })
        ));

        // So is JSON that is no object, or is to go into something else. It was
        // dropped without a word.
        for (input, partial_json) in
            [(json!({"a": 1}), "[1]"), (json!([1]), r#"{"a":1}"#)]
        {
            let mut block = Block::ToolUse {
                call: tool::Use::new("n", input.clone()),
            };
            assert!(matches!(
                block.merge_deltas([Delta::Json {
                    partial_json: partial_json.into()
                }]),
                Err(DeltaError::Parse { .. })
            ));
            let Block::ToolUse { call } = block else {
                unreachable!()
            };
            assert_eq!(call.input, input);
        }

        // A thought delta carrying a signature replaces the thought whole;
        // a lone signature completes an unsigned one, but never re-signs.
        let mut thought: Block = serde_json::from_value(
            json!({ "type": "thinking", "thinking": "a", "signature": "" }),
        )
        .unwrap();
        thought.merge_deltas([Delta::thought("b")]).unwrap();
        assert!(!thought.is_complete_thought());
        thought
            .merge_deltas([Delta::Signature {
                signature: "sig".into(),
            }])
            .unwrap();
        assert!(thought.is_complete_thought());
        assert!(
            thought
                .merge_deltas([Delta::Signature {
                    signature: "again".into()
                }])
                .is_err()
        );
        thought
            .merge_deltas([Delta::Thought {
                thinking: "whole".into(),
                signature: Some("new".into()),
                estimated_tokens: None,
            }])
            .unwrap();
        assert!(matches!(
            &thought,
            Block::Thought { thought, signature }
                if thought == "whole" && signature == "new"
        ));

        // Redacted thoughts take one signature, into an empty block only.
        let mut redacted = Block::RedactedThought {
            signature: "".into(),
        };
        let delta = || Delta::RedactedThought {
            signature: "r".into(),
        };
        redacted.merge_deltas([delta()]).unwrap();
        assert!(redacted.merge_deltas([delta()]).is_err());
    }

    #[test]
    fn push_delta_refuses_lone_json() {
        let mut content = Content::text("a");
        content
            .push_delta(Delta::Text { text: "b".into() })
            .unwrap();
        assert_eq!(content.to_string().trim(), "ab");
        assert!(matches!(
            content.push_delta(Delta::Json {
                partial_json: "{}".into()
            }),
            Err(DeltaError::ContentMismatch { .. })
        ));
    }

    #[test]
    fn roles_name_and_toggle() {
        for (role, name, lower, toggled) in [
            (Role::User, "User", "user", Role::Assistant),
            (Role::Assistant, "Assistant", "assistant", Role::User),
            (Role::System, "System", "system", Role::System),
        ] {
            assert_eq!(role.as_str(), name);
            assert_eq!(role.as_lowercase(), lower);
            assert_eq!(role.toggle(), toggled);
        }
        assert_eq!(markers::User.to_string(), "User");
        assert_eq!(markers::Assistant.to_string(), "Assistant");
        assert_eq!(markers::System.to_string(), "System");
    }

    #[test]
    fn message_accessors_and_conversions() {
        let call = crate::tool::Use::new("python", json!({})).with_id("t");
        let asked = Message::new(
            Role::Assistant,
            vec![Block::text("Running."), call.clone().into()],
        );
        assert_eq!(asked.tool_use().unwrap().id, "t");
        assert!(asked.server_tool_use().is_none());
        assert!(asked.tool_result().is_none());

        let server: Block = serde_json::from_str(include_str!(
            "../../test/data/server_tools/server_tool_use.json"
        ))
        .unwrap();
        let searched = Message::new(Role::Assistant, server);
        assert!(searched.server_tool_use().is_some());
        assert!(searched.tool_use().is_none());

        let answer: UserMessage = crate::tool::Result::new("t", "1").into();
        let answer = Message::from(answer);
        assert_eq!(answer.leading_tool_result_ids().collect::<Vec<_>>(), ["t"]);
        assert!(answer.tool_result().is_some());

        let owned: UserMessage = String::from("hi").into();
        let blocks: Vec<Block> = owned.clone().into_iter().collect();
        assert_eq!(blocks.len(), 1);
        let content: Content = owned.into();
        assert_eq!(content.len(), 1);
        let text = AssistantMessage::text("prefill");
        assert_eq!(text.len(), 1);

        let response: crate::response::Message =
            serde_json::from_str(include_str!(
                "../../test/data/system_after_server_tool.response.json"
            ))
            .unwrap();
        let assistant: AssistantMessage = response.into();
        assert!(!assistant.is_empty());

        let wrong: Cow<'static, str> = WrongRole {
            expected: Role::User,
            actual: Role::Assistant,
        }
        .into();
        assert!(wrong.contains("User"), "{wrong}");

        let parts: Content = (&["a", "b"][..]).into();
        assert_eq!(parts.len(), 2);
    }

    /// Each request captured 2026-12-23, built with the crate's own API: a
    /// file in a document, an image and a container upload, a search result,
    /// and custom content with an image in it.
    #[test]
    fn captured_requests_are_what_we_build() {
        fn blocks(request: &str) -> Vec<Block> {
            let prompt: crate::Prompt = crate::utils::roundtrip(request);
            prompt.messages[0].content.to_vec()
        }

        let document =
            blocks(include_str!("../../test/data/requests/file_document.json"));
        assert_eq!(
            document[0],
            Block::Document {
                source: DocumentSource::from_file_id(
                    "file_01MFPKZ7xm9g7JUdzV7HuHQH"
                ),
                title: Some("Zorblax facts".into()),
                context: Some("A synthetic test document.".into()),
                citations: Some(CitationsConfig { enabled: true }),
                cache_control: None,
            }
        );

        let image =
            blocks(include_str!("../../test/data/requests/file_image.json"));
        assert_eq!(
            image[0],
            Image::from_file_id("file_012XEGvdi1eRzTm87DsyjVbt").into()
        );

        let upload = blocks(include_str!(
            "../../test/data/requests/container_upload.json"
        ));
        assert_eq!(
            upload[0],
            Block::container_upload("file_01Y598Veox7CdQqPqqnPr8kW")
        );

        let search =
            blocks(include_str!("../../test/data/requests/search_result.json"));
        assert_eq!(
            search[0],
            SearchResult::new(
                "kb://zorblax",
                "Zorblax facts",
                [
                    "The sky on planet Zorblax is purple.",
                    "The ground on planet Zorblax is orange.",
                ],
            )
            .with_citations()
            .into()
        );

        let content = blocks(include_str!(
            "../../test/data/requests/content_with_image.json"
        ));
        let Block::Document {
            source:
                DocumentSource::Content {
                    content: DocumentContent::Chunks(chunks),
                },
            ..
        } = &content[0]
        else {
            panic!("expected custom content");
        };
        assert!(matches!(
            chunks[..],
            [
                DocumentChunk::Text { .. },
                DocumentChunk::Image { .. },
                DocumentChunk::Text { .. },
            ]
        ));
    }

    /// Captured live 2026-12-23: a file uploaded into the code execution
    /// container, and the file a command made of it, both ways.
    #[test]
    fn a_container_upload_yields_an_output_file() {
        let message: crate::response::Message =
            crate::utils::roundtrip(include_str!(
                "../../test/data/files/container_upload.response.json"
            ));
        let streamed = crate::stream::tests::assembled_sse(include_str!(
            "../../test/data/files/container_upload.sse.stream.txt"
        ));
        for message in [message, streamed] {
            let outputs: Vec<&FileId> = message
                .inner
                .content
                .iter()
                .filter_map(|block| match block {
                    Block::BashCodeExecutionToolResult {
                        content:
                            BashCodeExecutionResultContent::Result {
                                content, ..
                            },
                        ..
                    } => Some(content.iter().map(|output| &output.file_id)),
                    _ => None,
                })
                .flatten()
                .collect();
            assert_eq!(outputs.len(), 1, "{message:?}");
        }
    }

    #[test]
    fn blocks_we_send_can_be_cached_and_displayed() {
        for (mut block, display, len) in [
            (
                Block::container_upload("file_1"),
                "[Container upload (file:file_1)]",
                6,
            ),
            (
                SearchResult::new("kb://1", "Facts", ["ab", "c"]).into(),
                "[Search result: Facts (kb://1)]",
                3,
            ),
            (
                Image::from_file_id("file_1").into(),
                "[Image (file:file_1)]",
                6,
            ),
        ] {
            assert_eq!(block.len(), len);
            assert!(block.server_tool_result_id().is_none());
            assert!(block.cache());
            assert!(block.is_cached());
            let wire = serde_json::to_string(&block).unwrap();
            assert_eq!(serde_json::from_str::<Block>(&wire).unwrap(), block);
            assert!(block.uncache());
            // Markdown escapes the brackets.
            let shown = block.to_string().replace('\\', "");
            assert_eq!(shown, display);
        }
    }

    #[test]
    fn document_sources() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("a.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        assert!(DocumentSource::from_file(dir.path().join("nope")).is_err());

        let content = DocumentSource::from_content(["abc"]);
        for (source, display, len) in [
            (
                DocumentSource::from_file(&pdf).unwrap(),
                "[Document (application/pdf)]",
                8,
            ),
            (
                DocumentSource::from_base64("QUJD"),
                "[Document (application/pdf)]",
                4,
            ),
            (
                DocumentSource::from_url("https://x.io/a.pdf"),
                "[Document (https://x.io/a.pdf)]",
                18,
            ),
            (
                DocumentSource::from_text("hello"),
                "[Document (text/plain)]",
                5,
            ),
            (content, "[Document (1 blocks)]", 3),
            (
                DocumentSource::from_file_id("file_1"),
                "[Document (file:file_1)]",
                6,
            ),
        ] {
            assert_eq!(source.to_string(), display);
            assert_eq!(source.len(), len, "{display}");
            let block: Block = source.clone().into();
            assert_eq!(block.len(), len);
            assert!(matches!(
                Block::document_with_citations(source),
                Block::Document {
                    citations: Some(CitationsConfig { enabled: true }),
                    ..
                }
            ));
        }
        assert_eq!(DocumentMediaType::Pdf.to_string(), "application/pdf");
        assert_eq!(PlainTextMediaType::Plain.to_string(), "text/plain");
        assert_eq!(CacheTtl::FiveMinutes.to_string(), "5m");
        assert_eq!(CacheTtl::OneHour.to_string(), "1h");
        assert!(matches!(
            Block::tool_reference("python"),
            Block::ToolReference { tool_name, .. } if tool_name == "python"
        ));
    }

    /// A breakpoint on a declining model's call outlives the call.
    #[test]
    fn dropping_declined_blocks_keeps_the_breakpoint() {
        use crate::prompt::{FallbackInfo, FallbackTrigger};

        let fallback = || Block::Fallback {
            from: FallbackInfo::new(crate::Id::Opus56),
            to: FallbackInfo::new(crate::Id::Opus5),
            trigger: FallbackTrigger::Refusal { category: None },
        };
        let mut call = Block::from(
            crate::tool::Use::new("f", serde_json::json!({})).with_id("x"),
        );
        call.cache_1h();

        let mut turn = Content(vec!["One.".into(), call.clone(), fallback()]);
        assert_eq!(turn.drop_declined(), [call.clone()]);
        assert_eq!(turn[0].cache_control(), Some(&CacheControl::one_hour()));
        assert!(turn[1].is_fallback());

        // One already there stays as it is.
        let mut marked = Block::from("One.");
        marked.cache();
        let mut turn = Content(vec![marked.clone(), call.clone(), fallback()]);
        turn.drop_declined();
        assert_eq!(turn[0], marked);

        // Nothing before it can hold one.
        let mut turn = Content(vec![call, fallback(), "Two.".into()]);
        turn.drop_declined();
        assert!(!turn.has_cache());
    }

    /// Live (Haiku 4.5, 2026-12-23): the API accepts these requests' forms,
    /// and each is sent back out as it was read.
    #[test]
    fn captured_document_and_image_requests_round_trip() {
        use crate::{Prompt, utils::roundtrip};

        let prompt: Prompt = roundtrip(include_str!(
            "../../test/data/documents/requests/content_string.json"
        ));
        let Block::Document { source, .. } = &prompt.messages[0].content[0]
        else {
            panic!("expected a document");
        };
        assert_eq!(source.to_string(), "[Document (text)]");
        assert_eq!(source.len(), 38);

        let prompt: Prompt = roundtrip(include_str!(
            "../../test/data/images/requests/oversized_error.json"
        ));
        assert!(matches!(
            &prompt.messages[0].content[0],
            Block::Image {
                transformations: Some(ImageTransformations {
                    oversized_image: Some(OversizedImage::Error),
                }),
                ..
            }
        ));

        // An empty object is the same as none, and stays one.
        let _: Block = roundtrip(
            r#"{"type":"image","source":{"type":"url","url":"u"},
                "transformations":{}}"#,
        );
    }

    /// Live (Haiku 4.5, 2026-12-23): string content is cited as one block.
    #[test]
    fn captured_string_content_is_one_citable_block() {
        let reply: crate::response::Message =
            crate::utils::roundtrip(include_str!(
                "../../test/data/documents/content_string.response.json"
            ));
        assert!(matches!(
            &reply.inner.content[0],
            Block::Text { citations: Some(citations), .. }
                if matches!(
                    citations[..],
                    [Citation::ContentBlockLocation {
                        start_block_index: 0,
                        end_block_index: 1,
                        ..
                    }]
                )
        ));
    }

    #[test]
    fn media_types() {
        for (name, media_type) in [
            ("a.jpg", MediaType::Jpeg),
            ("a.jpeg", MediaType::Jpeg),
            ("a.png", MediaType::Png),
            ("a.gif", MediaType::Gif),
            ("a.webp", MediaType::Webp),
        ] {
            assert_eq!(MediaType::detect(name), Some(media_type));
            assert!(MediaType::is_supported(name));
            assert!(media_type.to_string().starts_with("image/"));
        }
        assert!(!MediaType::is_supported("a.bmp"));
        assert_eq!(
            Image::Url {
                url: "https://x.io/a.png".into()
            }
            .len(),
            18
        );
    }

    #[cfg(feature = "image")]
    #[test]
    fn media_types_convert_to_and_from_image_formats() {
        for media_type in MediaType::SUPPORTED {
            let format: image::ImageFormat = (*media_type).into();
            assert_eq!(MediaType::try_from(format).unwrap(), *media_type);
        }
        let err = MediaType::try_from(image::ImageFormat::Bmp).unwrap_err();
        assert!(err.to_string().contains("Bmp"));
    }

    #[cfg(feature = "png")]
    #[test]
    fn rgba_image_becomes_a_png_block() {
        let block: Block = image::RgbaImage::new(1, 1).into();
        assert!(matches!(
            block,
            Block::Image {
                image: Image::Base64 {
                    media_type: MediaType::Png,
                    ..
                },
                ..
            }
        ));
    }

    // The server-tool block round-trips replay captured wire fixtures from
    // `test/data/server_tools/` through `utils::roundtrip`, which asserts an
    // exact serialize-back. See `test/data/README.md` for the capture
    // discipline and per-fixture provenance.

    /// The API takes one marker per `mcp_tool_result`, on it or on one of its
    /// blocks, and none on a listing (live, 2026-12-23).
    #[test]
    fn mcp_blocks_cache_like_the_api() {
        let block = |json| serde_json::from_str::<Block>(json).unwrap();
        let mut result = block(include_str!(
            "../../test/data/server_tools/mcp_tool_result.json"
        ));
        let Block::McpToolResult {
            content: McpToolResultContent::Blocks(content),
            ..
        } = &mut result
        else {
            panic!("expected McpToolResult: {result:?}");
        };
        content.cache();
        assert!(result.is_cached());
        assert!(result.cache());
        assert_eq!(result.content_cache_controls().len(), 0);
        assert!(result.uncache());
        assert!(!result.is_cached());

        assert!(
            block(include_str!(
                "../../test/data/server_tools/mcp_tool_use.json"
            ))
            .cache()
        );
        assert!(
            !block(include_str!(
                "../../test/data/server_tools/mcp_tool_listing.json"
            ))
            .cache()
        );
    }

    /// A string, no content at all (both of which the API takes back) and a
    /// shape we don't know.
    #[test]
    fn mcp_tool_result_content_forms() {
        let parse = |rest: &str| {
            let json = format!(
                r#"{{"type":"mcp_tool_result","tool_use_id":"m"{rest}}}"#
            );
            match serde_json::from_str(&json).unwrap() {
                Block::McpToolResult { content, .. } => content,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(parse(""), McpToolResultContent::default());
        assert_eq!(parse(r#","content":"hi""#), "hi".into());
        for (unknown, is_blocks) in [
            // A block of its own, as in any other content.
            (r#"[{"type":"hologram"}]"#, true),
            (r#"{"type":"hologram"}"#, false),
        ] {
            let content = parse(&format!(r#","content":{unknown}"#));
            assert_eq!(
                matches!(content, McpToolResultContent::Blocks(_)),
                is_blocks
            );
            assert_eq!(serde_json::to_string(&content).unwrap(), unknown);
        }
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn mcp_blocks_render_like_server_tools() {
        use crate::markdown::{Options, ToMarkdown};

        let content: Content = [
            include_str!("../../test/data/server_tools/mcp_tool_listing.json"),
            include_str!("../../test/data/server_tools/mcp_tool_use.json"),
            include_str!("../../test/data/server_tools/mcp_tool_result.json"),
        ]
        .into_iter()
        .map(|json| serde_json::from_str::<Block>(json).unwrap())
        .collect();
        assert_eq!(content.to_string(), "", "hidden by default");
        let shown = content
            .markdown_custom(Options {
                tool_use: true,
                tool_results: true,
                ..Default::default()
            })
            .unwrap()
            .to_string();
        assert!(shown.contains("mcp_tool_use"), "{shown}");
        assert!(shown.contains("Available pages"), "{shown}");
        assert!(!shown.contains("mcp_tool_listing"), "{shown}");
    }

    #[test]
    fn server_tool_use_block_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/server_tool_use.json"
        ));
        assert!(block.is_server_tool_use());
        let Block::ServerToolUse { call } = &block else {
            panic!("expected ServerToolUse");
        };
        assert_eq!(call.id, "srvtoolu_01XAxdGfRL2vypN6SF17MJXT");
        assert_eq!(call.name, "web_search");
    }

    #[test]
    fn tool_use_block_with_caller_roundtrip() {
        // A programmatic-tool-calling `tool_use`: a code-execution container
        // called `query_sales` on the model's behalf, so the block carries a
        // `caller` of `code_execution_20260120` with the `srvtoolu_` id of the
        // code-execution call. Captured live on Sonnet 4.6 (PTC is not
        // available on Haiku); see `test/data/README.md`.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/ptc_tool_use.json"
        ));
        let Block::ToolUse { call } = &block else {
            panic!("expected ToolUse");
        };
        assert_eq!(call.id, "toolu_01Ep3muNAqgo6WcHSNzL7cYK");
        assert_eq!(call.name, "query_sales");
        assert_eq!(
            call.caller,
            Some(crate::tool::Caller::code_execution_20260120(
                "srvtoolu_01EnSeFfRxcsNTUgLjYHD5XG"
            ))
        );
    }

    #[test]
    fn memory_tool_use_block_roundtrip() {
        // The `memory` tool is *client-executed*: it comes back as an ordinary
        // `tool_use` (not `server_tool_use`) carrying a `direct` caller — both
        // verified here against bytes captured live on Haiku 4.5. See
        // `test/data/README.md`.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/memory_tool_use.json"
        ));
        let Block::ToolUse { call } = &block else {
            panic!(
                "expected ToolUse (memory is client-executed, not a server tool)"
            );
        };
        assert_eq!(call.name, "memory");
        assert_eq!(call.caller, Some(crate::tool::Caller::direct()));
        assert_eq!(call.input["command"], "view");
    }

    #[test]
    fn web_search_tool_result_block_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/web_search_result.json"
        ));
        let Block::WebSearchToolResult {
            tool_use_id,
            content,
            caller,
            ..
        } = &block
        else {
            panic!("expected WebSearchToolResult");
        };
        assert_eq!(tool_use_id, "srvtoolu_01XAxdGfRL2vypN6SF17MJXT");
        assert!(matches!(
            content,
            WebSearchToolResultContent::Results(r) if r.len() == 2
        ));
        // The API reports who called the tool; this one was a direct call.
        assert_eq!(
            caller.as_ref(),
            Some(&crate::tool::Caller::Known(
                crate::tool::KnownCaller::Direct
            ))
        );
    }

    #[test]
    fn web_search_tool_result_error_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/web_search_error.json"
        ));
        let Block::WebSearchToolResult { content, .. } = &block else {
            panic!("expected WebSearchToolResult");
        };
        assert!(matches!(
            content,
            WebSearchToolResultContent::Error(e)
                if e.error_code == "max_uses_exceeded"
        ));
    }

    #[test]
    fn web_fetch_tool_result_block_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/web_fetch_result.json"
        ));
        let Block::WebFetchToolResult {
            tool_use_id,
            content,
            caller,
            ..
        } = &block
        else {
            panic!("expected WebFetchToolResult");
        };
        assert_eq!(tool_use_id, "srvtoolu_018ABFMzLzbdKgAKd3MFBtiN");
        let WebFetchToolResultContent::Result {
            url,
            content,
            retrieved_at,
        } = content
        else {
            panic!("expected a successful fetch");
        };
        assert_eq!(url, "https://www.rust-lang.org");
        assert_eq!(retrieved_at.as_deref(), Some("2026-06-04T15:49:37.688665"));
        assert_eq!(content.title.as_deref(), Some("Rust Programming Language"));
        assert!(matches!(content.source, DocumentSource::PlainText { .. }));
        // A plain fetch (no citations requested) omits the citations config.
        assert!(content.citations.is_none());
        assert_eq!(
            caller.as_ref(),
            Some(&crate::tool::Caller::Known(
                crate::tool::KnownCaller::Direct
            ))
        );
    }

    #[test]
    fn web_fetch_tool_result_pdf_roundtrip() {
        // PDFs come back as base64 application/pdf with no title.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/web_fetch_pdf.json"
        ));
        let Block::WebFetchToolResult { content, .. } = &block else {
            panic!("expected WebFetchToolResult");
        };
        let WebFetchToolResultContent::Result { content, .. } = content else {
            panic!("expected a successful fetch");
        };
        assert!(content.title.is_none());
        assert!(matches!(
            content.source,
            DocumentSource::Base64 {
                media_type: DocumentMediaType::Pdf,
                ..
            }
        ));
    }

    #[test]
    fn web_fetch_tool_result_error_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/web_fetch_error.json"
        ));
        let Block::WebFetchToolResult { content, .. } = &block else {
            panic!("expected WebFetchToolResult");
        };
        assert!(matches!(
            content,
            WebFetchToolResultContent::Error { error_code }
                if error_code == "url_not_accessible"
        ));
    }

    #[test]
    fn tool_search_tool_result_block_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/tool_search_result.json"
        ));
        let Block::ToolSearchToolResult {
            tool_use_id,
            content,
            ..
        } = &block
        else {
            panic!("expected ToolSearchToolResult");
        };
        assert_eq!(tool_use_id, "srvtoolu_01ABC123");
        let ToolSearchToolResultContent::Results { tool_references } = content
        else {
            panic!("expected Results");
        };
        assert_eq!(tool_references[0].tool_name, "get_weather");
    }

    #[test]
    fn tool_search_tool_result_error_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/tool_search_error.json"
        ));
        let Block::ToolSearchToolResult { content, .. } = &block else {
            panic!("expected ToolSearchToolResult");
        };
        assert!(matches!(
            content,
            ToolSearchToolResultContent::Error {
                error_code,
                error_message: Some(_),
            } if error_code == "invalid_tool_input"
        ));
    }

    #[test]
    fn code_execution_tool_result_block_roundtrip() {
        // The completion of a programmatic-tool-calling run: the container's
        // captured stdout/exit code. Note the undocumented `abort_reason`
        // (explicit `null` on the wire), which the round-trip would catch if
        // dropped. Captured live on Sonnet 4.6; see `test/data/README.md`.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/code_execution_result.json"
        ));
        let Block::CodeExecutionToolResult {
            tool_use_id,
            content,
            ..
        } = &block
        else {
            panic!("expected CodeExecutionToolResult");
        };
        assert_eq!(tool_use_id, "srvtoolu_01EnSeFfRxcsNTUgLjYHD5XG");
        let CodeExecutionResultContent::Result {
            stdout,
            return_code,
            abort_reason,
            ..
        } = content
        else {
            panic!("expected plain output");
        };
        assert_eq!(*return_code, 0);
        assert!(abort_reason.is_none());
        assert!(stdout.contains("Highest: West"));
    }

    #[test]
    fn encrypted_code_execution_result_roundtrip() {
        // Dynamic filtering: code that called `web_search` has its stdout
        // encrypted, but not its stderr (here a traceback). Unlike the plain
        // result it carries no `abort_reason`. Live, Haiku 5.5.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/encrypted_code_execution_result.json"
        ));
        let Block::CodeExecutionToolResult { content, .. } = &block else {
            panic!("expected CodeExecutionToolResult");
        };
        let CodeExecutionResultContent::Encrypted {
            stderr,
            return_code: 1,
            ..
        } = content
        else {
            panic!("expected encrypted output");
        };
        assert!(stderr.contains("Traceback"));
    }

    #[test]
    fn code_execution_file_output_roundtrip() {
        // Python that wrote a file to `$OUTPUT_DIR`. Live, Haiku 5.5.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/code_execution_file_output.json"
        ));
        let Block::CodeExecutionToolResult {
            content: CodeExecutionResultContent::Result { content: files, .. },
            ..
        } = &block
        else {
            panic!("expected a completed run");
        };
        assert_eq!(
            files,
            &[CodeExecutionOutput::new("file_01ANinXFb1ggpiNyCaReTNxD")]
        );
    }

    #[test]
    fn code_execution_error_roundtrip() {
        // Documented, not captured: the failure is hard to provoke.
        let content: CodeExecutionResultContent = crate::utils::roundtrip(
            r#"{"type":"code_execution_tool_result_error","error_code":"unavailable"}"#,
        );
        assert!(matches!(
            content,
            CodeExecutionResultContent::Error { error_code, .. }
                if error_code == "unavailable"
        ));
    }

    /// A result shape from the future is kept verbatim, so one new `type`
    /// can't fail a whole live response.
    #[test]
    fn unknown_server_tool_result_content_round_trips() {
        for ty in [
            "web_search_tool_result",
            "web_fetch_tool_result",
            "tool_search_tool_result",
            "code_execution_tool_result",
            "bash_code_execution_tool_result",
            "text_editor_code_execution_tool_result",
            "advisor_tool_result",
        ] {
            let block: Block = crate::utils::roundtrip(&format!(
                r#"{{"type":"{ty}","tool_use_id":"srvtoolu_1","content":{{"type":"from_the_future","n":1}}}}"#
            ));
            assert!(!block.is_modeled(), "{block:?}");
        }
    }

    #[test]
    fn bash_code_execution_result_block_roundtrip() {
        // A `bash_code_execution` command's captured output. Live, Haiku 4.5.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/bash_code_execution_result.json"
        ));
        let Block::BashCodeExecutionToolResult { content, .. } = &block else {
            panic!("expected BashCodeExecutionToolResult");
        };
        let BashCodeExecutionResultContent::Result {
            stdout,
            return_code,
            ..
        } = content
        else {
            panic!("expected a ran command, not a tool error");
        };
        assert_eq!(*return_code, 0);
        assert!(stdout.contains("hello"));
    }

    #[test]
    fn bash_code_execution_file_output_roundtrip() {
        // A command that wrote a file to `$OUTPUT_DIR`: the result `content`
        // carries a `bash_code_execution_output` block with the Files API
        // `file_id`. Live, Sonnet 4.6 (captured via the `$OUTPUT_DIR` route;
        // files in `/tmp`/cwd never surface). See #32.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/bash_code_execution_file_output.json"
        ));
        let Block::BashCodeExecutionToolResult { content, .. } = &block else {
            panic!("expected BashCodeExecutionToolResult");
        };
        let BashCodeExecutionResultContent::Result { content: files, .. } =
            content
        else {
            panic!("expected a ran command");
        };
        assert_eq!(files.len(), 1);
        assert!(files[0].file_id.as_str().starts_with("file_"));
    }

    #[test]
    fn text_editor_code_execution_create_result_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/text_editor_code_execution_create_result.json"
        ));
        let Block::TextEditorCodeExecutionToolResult { content, .. } = &block
        else {
            panic!("expected TextEditorCodeExecutionToolResult");
        };
        assert!(matches!(
            content,
            TextEditorCodeExecutionResultContent::Create {
                is_file_update: false
            }
        ));
    }

    #[test]
    fn text_editor_code_execution_view_result_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/text_editor_code_execution_view_result.json"
        ));
        let Block::TextEditorCodeExecutionToolResult { content, .. } = &block
        else {
            panic!("expected TextEditorCodeExecutionToolResult");
        };
        // `num_lines`/`start_line`/`total_lines` are the wire's snake_case, not
        // the docs' camelCase — the round-trip catches that drift.
        let TextEditorCodeExecutionResultContent::View {
            file_type,
            total_lines,
            ..
        } = content
        else {
            panic!("expected a view result");
        };
        assert_eq!(file_type, "text");
        assert_eq!(*total_lines, Some(3));
    }

    #[test]
    fn text_editor_code_execution_view_image_roundtrip() {
        // An image has no lines: the counts are explicit `null`s. Live, Haiku
        // 4.5.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/text_editor_code_execution_view_image_result.json"
        ));
        assert!(matches!(
            block,
            Block::TextEditorCodeExecutionToolResult {
                content: TextEditorCodeExecutionResultContent::View {
                    file_type,
                    num_lines: None,
                    start_line: None,
                    total_lines: None,
                    ..
                },
                ..
            } if file_type == "image"
        ));
    }

    #[test]
    fn text_editor_code_execution_str_replace_result_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/text_editor_code_execution_str_replace_result.json"
        ));
        let Block::TextEditorCodeExecutionToolResult { content, .. } = &block
        else {
            panic!("expected TextEditorCodeExecutionToolResult");
        };
        let TextEditorCodeExecutionResultContent::StrReplace {
            old_start,
            lines,
            ..
        } = content
        else {
            panic!("expected a str_replace result");
        };
        assert_eq!(*old_start, Some(1));
        assert!(lines.iter().flatten().any(|l| l.contains("debug")));
    }

    #[test]
    fn text_editor_code_execution_error_roundtrip() {
        // The error shape (`{error_code, error_message}`) — `error_message` is
        // undocumented (the docs show `error_code` alone) so the round-trip
        // would drop it if unmodeled. Live, Haiku 4.5.
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/text_editor_code_execution_error.json"
        ));
        let Block::TextEditorCodeExecutionToolResult { content, .. } = &block
        else {
            panic!("expected TextEditorCodeExecutionToolResult");
        };
        let TextEditorCodeExecutionResultContent::Error {
            error_code,
            error_message,
        } = content
        else {
            panic!("expected a tool error");
        };
        assert_eq!(error_code, "unavailable");
        assert!(error_message.is_some());
    }

    #[test]
    fn tool_reference_block_roundtrip() {
        let block: Block = crate::utils::roundtrip(include_str!(
            "../../test/data/server_tools/tool_reference.json"
        ));
        let Block::ToolReference { tool_name, .. } = &block else {
            panic!("expected ToolReference");
        };
        assert_eq!(tool_name, "get_weather");
        // The constructor produces the same block.
        assert_eq!(Block::tool_reference("get_weather"), block);
    }

    #[test]
    fn tool_references_nest_in_a_tool_result() {
        // The custom client-side tool-search shape: a `tool_result` whose
        // content is an array of `tool_reference` blocks.
        let json = serde_json::json!({
            "type": "tool_result",
            "tool_use_id": "toolu_your_tool_id",
            "content": [
                { "type": "tool_reference", "tool_name": "get_weather" },
                { "type": "tool_reference", "tool_name": "search_files" },
            ],
            "is_error": false,
        });
        let block: Block = serde_json::from_value(json.clone()).unwrap();
        let Block::ToolResult { result } = &block else {
            panic!("expected ToolResult");
        };
        let refs: Vec<_> = result
            .content
            .iter()
            .map(|b| match b {
                Block::ToolReference { tool_name, .. } => tool_name.as_ref(),
                _ => panic!("expected ToolReference"),
            })
            .collect();
        assert_eq!(refs, ["get_weather", "search_files"]);
        assert_eq!(serde_json::to_value(&block).unwrap(), json);
    }

    pub const CONTENT_SINGLE: &str = "\"Hello, world!\"";
    pub const CONTENT_MULTI: &str = r#"[
    {"type": "text", "text": "Hello, world!"},
    {"type": "text", "text": "How are you?"}
]"#;

    #[test]
    fn test_role_display() {
        assert_eq!(Role::User.to_string(), "User");
        assert_eq!(Role::Assistant.to_string(), "Assistant");
    }

    #[test]
    fn deserialize_content() {
        let content: Content = serde_json::from_str(CONTENT_SINGLE).unwrap();
        assert_eq!(content.to_string(), "Hello, world!");
        let content: Content = serde_json::from_str(CONTENT_MULTI).unwrap();
        assert_eq!(content.to_string(), "Hello, world!\n\nHow are you?");
    }

    pub const MESSAGE_JSON_SINGLE: &str =
        r#"{"role": "user", "content": "Hello, world"}"#;

    #[test]
    fn deserialize_message_single() {
        let message: Message =
            serde_json::from_str(MESSAGE_JSON_SINGLE).unwrap();
        // FIXME: This is really testing the Display impl. There should be a
        // separate test for that.
        assert_eq!(message.to_string(), "### User\n\nHello, world");
    }

    #[test]
    fn test_message_from_role_string_tuple() {
        let message: Message = (Role::User, "Hello, world!".to_string()).into();
        assert_eq!(message.to_string(), "### User\n\nHello, world!");
    }

    #[test]
    fn test_message_from_role_multi_part() {
        let message: Message = (Role::User, ["Hello, world!"]).into();
        assert_eq!(message.to_string(), "### User\n\nHello, world!");
        let content = vec!["Hello, world!", "How are you?"];
        let message: Message = (Role::User, content).into();
        assert_eq!(
            message.to_string(),
            "### User\n\nHello, world!\n\nHow are you?"
        );
    }

    #[test]
    fn test_message_is_empty() {
        let message: Message = (Role::User, "Hello, world!").into();
        assert!(!message.is_empty());
        let message: Message = Message::new(Role::User, Content(vec![]));
        assert!(message.is_empty());
    }

    #[test]
    fn test_message_tool_use() {
        let tool_use: Message = tool::Use::new("tool", serde_json::json!({}))
            .with_id("tool_123")
            .into();

        assert!(tool_use.tool_use().is_some());
    }

    #[test]
    #[cfg(feature = "markdown")]
    // Exercises the `From`/`Into` conversions into Content/Block/Message.
    fn test_block_and_content_conversions() {
        let content: Content = "Hello, world!".into();
        assert_eq!(content.to_string(), "Hello, world!");

        let content = Content::text("Hello, world!");
        assert_eq!(content.to_string(), "Hello, world!");

        let block: Block = "Hello, world!".into();
        assert_eq!(block.to_string(), "Hello, world!");

        let image: Image = Image::from_parts(MediaType::Png, "data".into());
        assert_eq!(image.to_string(), "![Image](data:image/png;base64,data)");

        let tool_use: Block = tool::Use::new("tool", serde_json::json!({}))
            .with_id("tool_123")
            .into();
        assert_eq!(
            tool_use.markdown_verbose().unwrap().as_ref(),
            "\n````json\n{\"type\":\"tool_use\",\"id\":\"tool_123\",\"name\":\"tool\",\"input\":{}}\n````"
        );

        let _message: Message = (Role::User, "Hello, world!").into();
    }

    #[test]
    #[cfg(feature = "markdown")]
    fn test_merge_deltas() {
        use crate::markdown::ToMarkdown;

        let mut block: Block = "Hello, world!".into();

        // this is allowed
        block.merge_deltas([]).unwrap();

        let deltas = [
            Delta::Text {
                text: ", how are you?".into(),
            },
            Delta::Text {
                text: " I'm fine.".into(),
            },
        ];

        block.merge_deltas(deltas).unwrap();

        assert_eq!(block.to_string(), "Hello, world!, how are you? I'm fine.");

        // with tool use
        let mut block: Block = Block::ToolUse {
            call: tool::Use::new("tool", serde_json::json!({}))
                .with_id("tool_123"),
        };

        // partial json to apply to the input portion
        let deltas = [Delta::Json {
            partial_json: r#"{"key": "value"}"#.into(),
        }];

        block.merge_deltas(deltas).unwrap();

        // by default tool use is hidden
        let opts = crate::markdown::Options::default().with_tool_use();

        let markdown = block.markdown_custom(opts).unwrap();

        assert_eq!(
            markdown.as_ref(),
            "\n````json\n{\"type\":\"tool_use\",\"id\":\"tool_123\",\"name\":\"tool\",\"input\":{\"key\":\"value\"}}\n````"
        );

        // test junk json
        let deltas = [Delta::Json {
            partial_json: "blabla".into(),
        }];
        let err = block.merge_deltas(deltas).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Cannot apply delta because deserialization failed because: Could not merge partial json `blabla` into `{\"key\":\"value\"}` because expected value at line 1 column 1"
        );

        // content mismatch
        let deltas = [Delta::Json {
            partial_json: "blabla".into(),
        }];
        let mut block = Block::Text {
            text: "Hello, world!".into(),
            citations: None,
            cache_control: None,
        };

        let err = block.merge_deltas(deltas).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Cannot apply delta because: `Delta::Json { partial_json: \"blabla\" }` canot be applied to `Block::Text`."
        );
    }

    #[test]
    fn test_message_len() {
        let mut message =
            Message::new(Role::User, Content::text("Hello, world!"));

        assert_eq!(message.len(), 1); // one text block

        message.content.push("How are you?");

        assert_eq!(message.len(), 2); // blocks
    }

    #[test]
    fn test_from_response_message() {
        let response = response::Message {
            inner: Message::new(
                Role::Assistant,
                Content::text("Hello, world!"),
            )
            .try_into()
            .unwrap(),
            id: "msg_123".into(),
            kind: None,
            model: crate::Id::Haiku45.into(),
            stop_reason: None,
            stop_sequence: None,
            stop_details: None,
            usage: Default::default(),
            container: None,
            diagnostics: None,
            incomplete_content: None,
            context_management: None,
            input_transformations: None,
            meta: Default::default(),
            unknown_deltas: vec![],
        };

        let message: Message = response.into();

        assert_eq!(message.to_string(), "### Assistant\n\nHello, world!");
    }

    #[test]
    fn test_from_role_cow() {
        let text: crate::Text = "Hello, world!".into();
        let message: Message = (Role::User, text).into();

        assert_eq!(message.to_string(), "### User\n\nHello, world!");
    }

    #[test]
    fn test_from_role_str() {
        let message: Message = (Role::User, "Hello, world!").into();

        assert_eq!(message.to_string(), "### User\n\nHello, world!");
    }

    #[test]
    fn test_content_is_empty() {
        let mut content = Content::text("Hello, world!");
        assert!(!content.is_empty());

        content = Content(vec![]);
        assert!(content.is_empty());
    }

    #[test]
    fn test_content_from_string() {
        let content: Content = "Hello, world!".to_string().into();
        assert_eq!(content.to_string(), "Hello, world!");
    }

    #[test]
    fn test_content_from_slice_of_str() {
        let content: Content = ["Hello, world!"].into();
        assert_eq!(content.to_string(), "Hello, world!");
    }

    #[test]
    fn test_content_from_block() {
        let content: Content = Block::text("Hello, world!").into();
        assert_eq!(content.to_string(), "Hello, world!");
    }

    #[test]
    #[cfg(feature = "markdown")]
    fn test_merge_deltas_error() {
        let mut text_block: Block = "Hello, world!".into();

        let json_deltas = [Delta::Json {
            partial_json: "{\"k\": \"v\"}".into(),
        }];

        let err = text_block.merge_deltas(json_deltas).unwrap_err();

        let mut json_block = Block::ToolUse {
            call: tool::Use::new("tool", serde_json::json!({}))
                .with_id("tool_123"),
        };

        let json_deltas = [Delta::Json {
            partial_json: "{\"k\": \"v\"}".into(),
        }];

        json_block.merge_deltas(json_deltas).unwrap();
        assert_eq!(
            json_block.markdown_verbose().unwrap().as_ref(),
            "\n````json\n{\"type\":\"tool_use\",\"id\":\"tool_123\",\"name\":\"tool\",\"input\":{\"k\":\"v\"}}\n````"
        );

        assert!(matches!(err, DeltaError::ContentMismatch { .. }));
    }

    #[test]
    #[cfg(feature = "markdown")]
    fn test_message_markdown() {
        use crate::markdown::ToMarkdown;

        // test user heading, single block
        let message = Message::new(Role::User, Content::text("Hello, world!"));

        let opts = crate::markdown::Options::default()
            .with_tool_use()
            .with_tool_results();

        assert_eq!(
            message.markdown_custom(opts).unwrap().to_string(),
            "### User\n\nHello, world!"
        );

        // test assistant heading, multiple blocks
        let message = Message::new(
            Role::Assistant,
            Content(vec!["Hello, world!".into(), "How are you?".into()]),
        );

        assert_eq!(
            message.markdown_custom(opts).unwrap().to_string(),
            "### Assistant\n\nHello, world!\n\nHow are you?"
        );

        // Test tool result (success)
        let message: Message =
            tool::Result::new("tool_123", Content::text("Hello, world!"))
                .into();

        assert_eq!(
            message.markdown_custom(opts).unwrap().to_string(),
            "### Tool\n\n````json\n{\"type\":\"tool_result\",\"tool_use_id\":\"tool_123\",\"content\":[{\"type\":\"text\",\"text\":\"Hello, world!\"}],\"is_error\":false}\n````"
        );

        // Test tool result (error)
        let message: Message =
            tool::Result::new("tool_123", Content::text("Hello, world!"))
                .error()
                .into();

        assert_eq!(
            message.markdown_custom(opts).unwrap().to_string(),
            "### Error\n\n````json\n{\"type\":\"tool_result\",\"tool_use_id\":\"tool_123\",\"content\":[{\"type\":\"text\",\"text\":\"Hello, world!\"}],\"is_error\":true}\n````"
        );
    }

    #[test]
    fn test_block_tool_use() {
        let expected =
            tool::Use::new("tool", serde_json::json!({})).with_id("tool_123");

        let block = Block::ToolUse {
            call: expected.clone(),
        };

        assert_eq!(block.tool_use(), Some(&expected));
    }

    #[test]
    fn test_block_from_str() {
        let block: Block = "Hello, world!".into();
        assert_eq!(block.to_string(), "Hello, world!");
    }

    #[test]
    fn test_block_from_string() {
        let block: Block = "Hello, world!".to_string().into();
        assert_eq!(block.to_string(), "Hello, world!");
    }

    #[test]
    #[cfg(feature = "png")]
    fn test_block_from_image() {
        let image = Image::from_parts(MediaType::Png, "data".into());
        let block: Block = image.into();
        assert_eq!(block.to_string(), "![Image](data:image/png;base64,data)");
    }

    // TODO: Image tests
    #[test]
    #[cfg(feature = "png")]
    fn test_block_from_rgba_image() {
        let image = image::RgbaImage::new(1, 1);
        let block: Block = image.into();
        assert!(matches!(block, Block::Image { .. }));
    }

    #[test]
    #[cfg(feature = "png")]
    fn test_block_from_dynamic_image() {
        let image = image::DynamicImage::new_rgba8(1, 1);
        let block: Block = image.into();
        assert!(matches!(block, Block::Image { .. }));
    }

    #[test]
    #[cfg(feature = "png")]
    fn test_image_from_compressed() {
        use std::io::Cursor;

        // Encode a sample image
        let expected = image::RgbaImage::new(1, 1);
        let mut encoded = Cursor::new(vec![]);
        expected
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();

        // Decode the image
        let image =
            Image::from_compressed(MediaType::Png, encoded.into_inner());
        let actual: image::RgbaImage = image.try_into().unwrap();

        assert_eq!(actual, expected);
    }

    /// The bug: a JPEG was always an error, as it was given an alpha channel.
    #[test]
    #[cfg(feature = "jpeg")]
    fn a_jpeg_is_encoded_on_white() {
        for (pixel, expected) in [
            ([200, 10, 10, 255], [200, 10, 10]),
            // Nothing to see, whatever its color is.
            ([0, 0, 0, 0], [255, 255, 255]),
            ([0, 0, 0, 128], [127, 127, 127]),
        ] {
            let rgba = image::RgbaImage::from_pixel(8, 8, image::Rgba(pixel));
            let image = Image::encode(MediaType::Jpeg, rgba).unwrap();
            assert!(matches!(
                image,
                Image::Base64 {
                    media_type: MediaType::Jpeg,
                    ..
                }
            ));
            let decoded = image.decode().unwrap();
            assert_eq!(decoded.dimensions(), (8, 8));
            let image::Rgba([shown @ .., _]) = *decoded.get_pixel(4, 4);
            for (shown, expected) in shown.into_iter().zip(expected) {
                // It is a lossy format.
                assert!(shown.abs_diff(expected) < 8, "{pixel:?}: {shown}");
            }
        }
    }

    #[test]
    fn test_image_url_source() {
        // URL sources need no image feature: construct, serde round-trip, and
        // render as a markdown image link via `Display`.
        let image = Image::from_url("https://example.com/cat.png");
        assert!(matches!(image, Image::Url { .. }));
        assert_eq!(image.to_string(), "![Image](https://example.com/cat.png)");
        assert_eq!(image.len(), "https://example.com/cat.png".len());

        let json = serde_json::to_value(&image).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "url",
                "url": "https://example.com/cat.png",
            })
        );

        let back: Image = serde_json::from_value(json).unwrap();
        assert_eq!(back.to_string(), image.to_string());
    }

    #[test]
    #[cfg(feature = "image")]
    fn test_image_url_cannot_decode() {
        let image = Image::from_url("https://example.com/cat.png");
        assert!(matches!(image.decode(), Err(ImageDecodeError::Url)));
        let image = Image::Base64 {
            media_type: MediaType::Png,
            data: "not base64".into(),
        };
        let error = image.decode().unwrap_err();
        assert!(matches!(error, ImageDecodeError::Base64(_)), "{error:?}");
        assert!(error.to_string().contains("Invalid symbol"), "{error}");
        let image = Image::from_file_id("file_1");
        assert!(matches!(image.decode(), Err(ImageDecodeError::File)));
    }

    #[test]
    fn test_user_message_try_from_message() {
        let message: Message = (Role::Assistant, "Imitation!").into();
        assert!(UserMessage::try_from(message).is_err());
        let message: Message = (Role::User, "Valid!").into();
        assert!(UserMessage::try_from(message).is_ok());
    }

    #[test]
    fn test_user_message_serde() {
        let message: Message = (Role::Assistant, "Imitation!").into();
        let invalid_json = serde_json::to_string(&message).unwrap();
        let ret: Result<UserMessage, _> = serde_json::from_str(&invalid_json);
        assert!(ret.is_err());
        let message: Message = (Role::User, "Valid!").into();
        let valid_json = serde_json::to_string(&message).unwrap();
        let ret: Result<UserMessage, _> = serde_json::from_str(&valid_json);
        assert!(ret.is_ok());
    }

    #[test]
    fn test_assistant_message_try_from_message() {
        let message: Message = (Role::User, "Imitation!").into();
        assert!(AssistantMessage::try_from(message).is_err());
        let message: Message = (Role::Assistant, "Valid!").into();
        assert!(AssistantMessage::try_from(message).is_ok());
    }

    #[test]
    fn test_assistant_message_serde() {
        let message: Message = (Role::User, "Imitation!").into();
        let invalid_json = serde_json::to_string(&message).unwrap();
        let ret: Result<AssistantMessage, _> =
            serde_json::from_str(&invalid_json);
        assert!(ret.is_err());
        let message: Message = (Role::Assistant, "Valid!").into();
        let valid_json = serde_json::to_string(&message).unwrap();
        let ret: Result<AssistantMessage, _> =
            serde_json::from_str(&valid_json);
        assert!(ret.is_ok());
    }

    #[test]
    fn test_system_message_serde() {
        let message: Message = (Role::User, "Imitation!").into();
        let invalid_json = serde_json::to_string(&message).unwrap();
        let ret: Result<SystemMessage, _> = serde_json::from_str(&invalid_json);
        assert!(ret.is_err());
        let message: Message = (Role::System, "Valid!").into();
        let valid_json = serde_json::to_string(&message).unwrap();
        let ret: Result<SystemMessage, _> = serde_json::from_str(&valid_json);
        assert!(ret.is_ok());
    }

    #[test]
    fn test_role_pinned_wire_equality() {
        // A role-pinned message and a runtime-role `Message` must serialize
        // byte-identically: the marker is a wire-invisible refinement.
        let pinned = AssistantMessage::text("Hello!");
        let erased = Message::from(pinned.clone());
        assert_eq!(
            serde_json::to_string(&pinned).unwrap(),
            serde_json::to_string(&erased).unwrap(),
        );
    }

    #[test]
    fn test_wrong_role_error() {
        let message: Message = (Role::Assistant, "Imitation!").into();
        let err = UserMessage::try_from(message).unwrap_err();
        assert_eq!(err.expected, Role::User);
        assert_eq!(err.actual, Role::Assistant);
    }

    #[test]
    fn test_user_message_from_iter() {
        // From an iterator of &str (via blanket Into<Block>).
        let msg: UserMessage = ["Hello,", "world!"].into_iter().collect();
        let blocks = &msg.content;
        assert_eq!(blocks.len(), 2);

        // From an iterator of tool::Result.
        let results = vec![
            tool::Result::new("tool_1", "ok"),
            tool::Result::new("tool_2", "parse error: ...").error(),
        ];
        let msg: UserMessage = results.into_iter().collect();
        let blocks = &msg.content;
        assert_eq!(blocks.len(), 2);
        assert!(matches!(blocks[0], Block::ToolResult { .. }));
        assert!(matches!(blocks[1], Block::ToolResult { .. }));
    }

    #[test]
    fn test_assistant_message_from_iter() {
        let msg: AssistantMessage =
            ["thinking...", "done."].into_iter().collect();
        let blocks = &msg.content;
        assert_eq!(blocks.len(), 2);
    }

    #[test]
    fn test_cache_control_default_serialization() {
        // Default ephemeral (5-minute) should serialize without ttl field
        let cc = CacheControl::default();
        let json = serde_json::to_string(&cc).unwrap();
        assert_eq!(json, r#"{"type":"ephemeral"}"#);
    }

    #[test]
    fn test_cache_control_ephemeral_convenience() {
        // ephemeral() convenience method should match default
        let cc = CacheControl::ephemeral();
        let json = serde_json::to_string(&cc).unwrap();
        assert_eq!(json, r#"{"type":"ephemeral"}"#);
    }

    #[test]
    fn test_cache_control_one_hour_serialization() {
        // 1-hour TTL should include the ttl field
        let cc = CacheControl::one_hour();
        let json = serde_json::to_string(&cc).unwrap();
        assert_eq!(json, r#"{"type":"ephemeral","ttl":"1h"}"#);
    }

    #[test]
    fn test_cache_control_default_deserialization() {
        // Deserialize without ttl field
        let json = r#"{"type":"ephemeral"}"#;
        let cc: CacheControl = serde_json::from_str(json).unwrap();
        assert_eq!(cc, CacheControl::Ephemeral { ttl: None });
    }

    #[test]
    fn test_cache_control_explicit_5m_deserialization() {
        // An explicit "5m" ttl round-trips (equivalent to omitting it).
        let json = r#"{"type":"ephemeral","ttl":"5m"}"#;
        let cc: CacheControl = serde_json::from_str(json).unwrap();
        assert_eq!(
            cc,
            CacheControl::Ephemeral {
                ttl: Some(CacheTtl::FiveMinutes)
            }
        );
        assert_eq!(serde_json::to_string(&cc).unwrap(), json);
    }

    #[test]
    fn test_cache_control_one_hour_deserialization() {
        // Deserialize with ttl field
        let json = r#"{"type":"ephemeral","ttl":"1h"}"#;
        let cc: CacheControl = serde_json::from_str(json).unwrap();
        assert_eq!(
            cc,
            CacheControl::Ephemeral {
                ttl: Some(CacheTtl::OneHour)
            }
        );
    }

    #[test]
    fn test_cache_control_roundtrip() {
        // Roundtrip for default
        let original = CacheControl::ephemeral();
        let json = serde_json::to_string(&original).unwrap();
        let deserialized: CacheControl = serde_json::from_str(&json).unwrap();
        assert_eq!(original, deserialized);

        // Roundtrip for 1-hour
        let original = CacheControl::one_hour();
        let json = serde_json::to_string(&original).unwrap();
        let deserialized: CacheControl = serde_json::from_str(&json).unwrap();
        assert_eq!(original, deserialized);
    }

    #[test]
    fn test_document_block_wire_shape() {
        // A plain-text document with citations enabled serializes to the
        // wire shape the API expects, and round-trips.
        let block = Block::document_with_citations(DocumentSource::from_text(
            "The sky on planet Zorblax is purple.",
        ));

        let value = serde_json::to_value(&block).unwrap();
        assert_eq!(value["type"], "document");
        assert_eq!(value["source"]["type"], "text");
        assert_eq!(value["source"]["media_type"], "text/plain");
        assert_eq!(value["citations"]["enabled"], true);

        let back: Block = serde_json::from_value(value).unwrap();
        assert!(matches!(
            back,
            Block::Document {
                citations: Some(CitationsConfig { enabled: true }),
                ..
            }
        ));
    }

    #[test]
    fn test_base64_document_source_wire_shape() {
        let value =
            serde_json::to_value(DocumentSource::from_base64("Zm9v")).unwrap();
        assert_eq!(value["type"], "base64");
        assert_eq!(value["media_type"], "application/pdf");
        assert_eq!(value["data"], "Zm9v");
        let encoded = DocumentSource::from_pdf(b"foo");
        assert_eq!(serde_json::to_value(encoded).unwrap(), value);
    }

    #[test]
    fn test_text_block_citations_field_roundtrips() {
        // A response text block carrying a CharLocation citation deserializes
        // and the citation survives a round-trip. Mirrors the response wire
        // form (citations omitted when absent, present when the API cites a
        // document).
        let json = r#"{
            "type": "text",
            "text": "The sky is purple.",
            "citations": [{
                "type": "char_location",
                "cited_text": "The sky on planet Zorblax is purple.",
                "document_index": 0,
                "start_char_index": 0,
                "end_char_index": 36
            }]
        }"#;

        let block: Block = serde_json::from_str(json).unwrap();
        let Block::Text {
            citations: Some(cs),
            ..
        } = &block
        else {
            panic!("expected a Text block with citations: {block:?}");
        };
        assert!(matches!(
            cs.as_slice(),
            [Citation::CharLocation {
                end_char_index: 36,
                ..
            }]
        ));

        // Absent citations are elided on the wire (not `"citations": null`).
        let plain = serde_json::to_value(Block::text("hi")).unwrap();
        assert!(plain.get("citations").is_none());
    }

    /// Text is as it was given, and as it was read, by default.
    #[cfg(not(feature = "langsan"))]
    #[test]
    fn text_is_left_alone_without_langsan() {
        let given = "a\r\nשלום 👩‍💻\r\nb\u{200b}";
        let block = Block::text(given);
        let json = serde_json::to_string(&block).unwrap();
        let read: Block = serde_json::from_str(&json).unwrap();
        for block in [block, read] {
            // Not its `Display`, which is Markdown with that feature, and
            // has line endings of its own.
            let Block::Text { text, .. } = block else {
                unreachable!()
            };
            assert_eq!(&*text, given);
        }
    }

    /// What [`Block::Text`] says of the `langsan` feature: the text between
    /// two disallowed characters goes too, and the marker counts it.
    #[cfg(feature = "langsan")]
    #[test]
    fn langsan_marks_what_it_cut() {
        assert_eq!(
            Content::text("a\r\nkept?\r\nb").first().unwrap(),
            &Block::text("a[8 BYTES SANITIZED]\nb"),
        );
        // The way around it: normalize what is known to be harmless.
        let normalized = "a\r\nkept?\r\nb".replace("\r\n", "\n");
        assert_eq!(normalized, "a\nkept?\nb");
        let Block::Text { text, .. } = Block::text(normalized.clone()) else {
            unreachable!()
        };
        assert_eq!(&*text, normalized);
    }

    /// Options that hide a call hide the call, not what was said before it.
    #[cfg(feature = "markdown")]
    #[test]
    fn a_hidden_call_hides_only_itself() {
        let call = tool::Use::new("ping", json!({})).with_id("toolu_1");
        let result = tool::Result::new("toolu_1", "Pong.");

        let said: Message = (
            Role::Assistant,
            vec![Block::text("Checking."), call.clone().into()],
        )
            .into();
        assert_eq!(said.to_string(), "### Assistant\n\nChecking.");
        let said: Message = (
            Role::User,
            vec![Block::text("Look."), result.clone().into()],
        )
            .into();
        assert_eq!(said.to_string(), "### User\n\nLook.");

        // Nothing else in the message: no heading for it either.
        assert_eq!(Message::from(call).to_string(), "");
        assert_eq!(Message::from(result).to_string(), "");
    }

    /// However a thought's deltas are batched, the block is the same.
    #[test]
    fn merge_deltas_keeps_an_earlier_batch_of_a_thought() {
        let block = |thought: &str, signature: &str| Block::Thought {
            thought: thought.to_owned().into(),
            signature: signature.to_owned().into(),
        };
        let signature = || Delta::Signature {
            signature: "sig".into(),
        };

        let mut thought = block("", "");
        thought
            .merge_deltas([Delta::thought("first "), Delta::thought("half, ")])
            .unwrap();
        thought
            .merge_deltas([Delta::thought("second half"), signature()])
            .unwrap();
        assert_eq!(thought, block("first half, second half", "sig"));

        // Signed: nothing goes on it, as one delta at a time.
        thought
            .merge_deltas([Delta::thought("more"), signature()])
            .unwrap_err();
        assert_eq!(thought, block("first half, second half", "sig"));
    }

    /// Both are optional in the API's reference.
    #[test]
    fn optional_request_fields_may_be_missing() {
        let result: Block = serde_json::from_value(
            json!({"type": "tool_result", "tool_use_id": "toolu_1"}),
        )
        .unwrap();
        assert_eq!(
            result,
            tool::Result::new("toolu_1", Content(vec![])).into()
        );

        let document: Block = serde_json::from_value(json!({
            "type": "document",
            "source": {"type": "text", "media_type": "text/plain", "data": "x"},
            "citations": {},
        }))
        .unwrap();
        assert!(matches!(
            document,
            Block::Document {
                citations: Some(CitationsConfig { enabled: false }),
                ..
            }
        ));
    }

    #[test]
    fn media_type_is_detected_from_the_extension() {
        for (name, detected) in [
            ("a.png", Some(MediaType::Png)),
            ("photo.PNG", Some(MediaType::Png)),
            ("IMG.JPG", Some(MediaType::Jpeg)),
            ("dir.d/a.b.jpeg", Some(MediaType::Jpeg)),
            ("x.apng", None),
            ("notpng", None),
            ("png", None),
            ("dir.png/file", None),
        ] {
            assert_eq!(MediaType::detect(name), detected, "{name}");
            assert_eq!(MediaType::is_supported(name), detected.is_some());
        }
    }
}
