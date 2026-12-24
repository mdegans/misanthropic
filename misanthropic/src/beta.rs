//! [`Beta`] feature flags for the `anthropic-beta` header, set on a
//! [`Client`](crate::Client) with [`Client::beta`](crate::Client::beta).
//!
//! Anthropic is the source of truth for which flags exist and which an
//! organization may use: a flag the API does not accept is answered with a
//! `400`. So nothing here is added to a request on the caller's behalf, and
//! any id can be sent as [`Beta::Custom`].

#[cfg(any(feature = "client", test))]
use std::collections::BTreeSet;
use std::{borrow::Cow, cmp::Ordering};

/// One `anthropic-beta` feature flag. A known flag is a variant; any other
/// id is [`Custom`](Self::Custom), and a string converts to whichever it
/// names (as [`Model`](crate::Model) does for model ids).
///
/// Two flags are equal, and ordered, by their [`name`](Self::name), so a
/// [`Custom`](Self::Custom) spelling of a known flag is the same flag.
///
/// A name without a date is always the feature's current flag, so what it sends
/// can change from one release of the crate to the next. An older flag that is
/// still of use has its date in its name, such as
/// [`FallbackCredit20260601`](Self::FallbackCredit20260601), and keeps it. To
/// pin any other, give its id.
///
/// Flags the API no longer needs are not here. Two of them do harm:
/// `files-api-2025-04-14` and `skills-2025-10-02` switch those endpoints back
/// to their old response shapes, which this crate doesn't read.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Beta {
    /// `interleaved-thinking-2025-05-14`: thinking between tool calls with
    /// [`Thinking::enabled`] on the models that still gate it (Opus 4.5,
    /// Haiku 4.5 and older Claude 4). Adaptive thinking interleaves with no
    /// flag; the Claude API accepts this one on any model and ignores it
    /// where it has no effect.
    ///
    /// [`Thinking::enabled`]: crate::prompt::Thinking
    InterleavedThinking,
    /// `fast-mode-2026-02-01`: [`Speed::Fast`] on the models that still gate
    /// it (Opus 5, in research preview). The models with [fast mode]
    /// generally available need no flag, and accept this one.
    ///
    /// [`Speed::Fast`]: crate::prompt::Speed::Fast
    /// [fast mode]: <https://platform.claude.com/docs/en/build-with-claude/fast-mode#feature-availability>
    FastMode,
    /// `server-side-fallback-2026-07-01`: [`Prompt::fallbacks`]. Without it
    /// the API rejects the field, and a [`Block::Fallback`] sent back.
    ///
    /// [`Prompt::fallbacks`]: crate::Prompt::fallbacks
    /// [`Block::Fallback`]: crate::prompt::message::Block::Fallback
    ServerSideFallback,
    /// `server-side-fallback-2026-06-01`: the older
    /// [`ServerSideFallback`](Self::ServerSideFallback), for Amazon Bedrock
    /// and Google-managed models, which refuse the newer one. This name stays
    /// with this flag; the undated one means the current revision.
    ServerSideFallback20260601,
    /// `fallback-credit-2026-07-01`: [`Prompt::fallback_credit_token`], on
    /// the retry and, for a refusal to come with a token, on the request that
    /// might be refused. (The server-side fallback flags do for both, but
    /// take the bare token only and don't report the outcome.)
    ///
    /// [`Prompt::fallback_credit_token`]: crate::Prompt::fallback_credit_token
    FallbackCredit,
    /// `fallback-credit-2026-06-01`: the older
    /// [`FallbackCredit`](Self::FallbackCredit), which takes no
    /// [`RedemptionMode`] and doesn't report the outcome. This name stays with
    /// this flag; the undated one means the current revision.
    ///
    /// [`RedemptionMode`]: crate::prompt::RedemptionMode
    FallbackCredit20260601,
    /// `resumption-2026-10-08`: [`Prompt::resumption`] and
    /// [`Prompt::server_timeout_minutes`].
    ///
    /// [`Prompt::resumption`]: crate::Prompt::resumption
    /// [`Prompt::server_timeout_minutes`]: crate::Prompt::server_timeout_minutes
    Resumption,
    /// `context-management-2025-06-27`: [context editing], for a
    /// [`Prompt::context_management`] with [`ClearToolUses`] or
    /// [`ClearThinking`].
    ///
    /// [context editing]: <https://platform.claude.com/docs/en/build-with-claude/context-editing>
    /// [`Prompt::context_management`]: crate::Prompt::context_management
    /// [`ClearToolUses`]: crate::prompt::ClearToolUses
    /// [`ClearThinking`]: crate::prompt::ClearThinking
    ContextManagement,
    /// `compact-2026-01-12`: [compaction at a token threshold], for a
    /// [`Prompt::context_management`] with [`Compact`]. It covers
    /// [`ClearToolUses`] too, but not [`ClearThinking`].
    ///
    /// [compaction at a token threshold]: <https://platform.claude.com/docs/en/build-with-claude/compaction-threshold>
    /// [`Prompt::context_management`]: crate::Prompt::context_management
    /// [`Compact`]: crate::prompt::Compact
    /// [`ClearToolUses`]: crate::prompt::ClearToolUses
    /// [`ClearThinking`]: crate::prompt::ClearThinking
    CompactThreshold,
    /// `compact-2026-09-04`: [compaction on demand], for a request that sets
    /// [`Prompt::compaction`] and for every later one that carries the
    /// signed [`Block::Compaction`] it returned.
    ///
    /// [compaction on demand]: <https://platform.claude.com/docs/en/build-with-claude/compaction-on-demand>
    /// [`Prompt::compaction`]: crate::Prompt::compaction
    /// [`Block::Compaction`]: crate::prompt::message::Block::Compaction
    CompactOnDemand,
    /// `mid-conversation-output-config-2026-07-01`: a new effort level
    /// partway through a conversation, with [`SystemMessage::effort`].
    ///
    /// [`SystemMessage::effort`]: crate::prompt::SystemMessage::effort
    MidConversationOutputConfig,
    /// `mid-conversation-system-clear-at-2026-08-21`: system messages
    /// that last for one turn, with [`SystemMessage::clear_at`].
    ///
    /// [`SystemMessage::clear_at`]: crate::prompt::SystemMessage::clear_at
    MidConversationSystemClearAt,
    /// `inline-tools-2026-09-15`: tools offered, withdrawn or defined partway
    /// through a conversation, with [`SystemMessage::add_tool`] and
    /// [`SystemMessage::remove_tool`].
    ///
    /// [`SystemMessage::add_tool`]: crate::prompt::SystemMessage::add_tool
    /// [`SystemMessage::remove_tool`]: crate::prompt::SystemMessage::remove_tool
    InlineTools,
    /// `mid-conversation-tool-changes-2026-07-01`: the part of
    /// [`InlineTools`](Self::InlineTools) that names tools from
    /// [`Prompt::tools`], for platforms without the rest.
    ///
    /// [`Prompt::tools`]: crate::Prompt::tools
    MidConversationToolChanges,
    /// `task-budgets-2026-03-13`: a [`TaskBudget`] for a whole agentic loop.
    ///
    /// [`TaskBudget`]: crate::prompt::TaskBudget
    TaskBudgets,
    /// `thinking-binding-controls-2026-08-01`: [`Thinking::block_binding`]
    /// on the request, and [`input_transformations`] on the response.
    ///
    /// [`Thinking::block_binding`]: crate::prompt::Thinking::block_binding
    /// [`input_transformations`]: crate::response::Message::input_transformations
    ThinkingBindingControls,
    /// `thinking-display-titles-2026-12-01`: [`ThinkingDisplay::Titles`].
    ///
    /// [`ThinkingDisplay::Titles`]: crate::prompt::ThinkingDisplay::Titles
    ThinkingDisplayTitles,
    /// `thinking-display-updates-2026-08-18`: [`ThinkingDisplay::Updates`].
    ///
    /// [`ThinkingDisplay::Updates`]: crate::prompt::ThinkingDisplay::Updates
    ThinkingDisplayUpdates,
    /// `thinking-token-count-2026-05-13`: [`Delta::estimated_tokens`], in a
    /// stream.
    ///
    /// [`Delta::estimated_tokens`]: crate::stream::Delta::estimated_tokens
    ThinkingTokenCount,
    /// `output-300k-2026-03-24`: [`Prompt::max_tokens`] up to 300,000 rather
    /// than 128,000, in a [batch] and on some models.
    ///
    /// [`Prompt::max_tokens`]: crate::Prompt#structfield.max_tokens
    /// [batch]: <https://platform.claude.com/docs/en/build-with-claude/batch-processing#extended-output-beta>
    Output300k,
    /// `message-threads-2026-08-12`: [message threads], for requests that set
    /// [`Prompt::thread`]. Send it on every request of a thread, with the
    /// same set of other flags.
    ///
    /// [message threads]: <https://platform.claude.com/docs/en/build-with-claude/message-threads>
    /// [`Prompt::thread`]: crate::Prompt::thread
    MessageThreads,
    /// `mcp-client-2025-11-20`: the [MCP connector], configured by an
    /// [`McpToolset`]. The three `McpClient*` flags are versions of one
    /// feature: a request takes **exactly one**, and sending two is a 400.
    ///
    /// [MCP connector]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector#mcp-beta-headers>
    /// [`McpToolset`]: crate::tool::McpToolset
    McpClient20251120,
    /// `mcp-client-2026-09-15`: [`McpClient20251120`] plus pinned tool lists.
    /// A response records each tool list the API fetched in a
    /// [`Block::McpToolListing`]. Not on Claude Platform on AWS or Microsoft
    /// Foundry.
    ///
    /// [`McpClient20251120`]: Self::McpClient20251120
    /// [`Block::McpToolListing`]: crate::prompt::message::Block::McpToolListing
    McpClient20260915,
    /// `mcp-client-2026-11-21`, the current version:
    /// [`McpClient20260915`](Self::McpClient20260915) plus the images MCP
    /// tools return, for the model and in the
    /// [`Block::McpToolResult`](crate::prompt::message::Block::McpToolResult).
    McpClient20261121,
    /// `advisor-tool-2026-03-01`: the [`Advisor`](crate::tool::Advisor) tool,
    /// and its results in a conversation it is no longer offered to.
    AdvisorTool,
    /// `computer-use-2025-11-24`: the `computer_20251124` [computer use
    /// tool], a `tool::Computer`. The toolset that succeeds it needs no flag.
    ///
    /// [computer use tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool#earlier-tool-versions>
    ComputerUse20251124,
    /// `computer-use-2025-01-24`: the `computer_20250124` one before it, for
    /// Claude Haiku 4.5.
    ComputerUse20250124,
    /// `user-profiles-billing-2026-10-01`: a [`BillingPolicy`], which bills
    /// the customer behind a user profile. Without the flag the API refuses
    /// a request that sets one, whoever it bills. Attributing requests to a
    /// [`UserProfileId`] needs no flag.
    ///
    /// [`BillingPolicy`]: crate::prompt::BillingPolicy
    /// [`UserProfileId`]: crate::UserProfileId
    UserProfilesBilling,
    /// Any other flag, by its exact id.
    Custom(Cow<'static, str>),
}

impl Beta {
    /// Every known flag (all variants but [`Custom`](Self::Custom)).
    pub const KNOWN: &'static [Self] = &[
        Self::InterleavedThinking,
        Self::FastMode,
        Self::ServerSideFallback,
        Self::ServerSideFallback20260601,
        Self::FallbackCredit,
        Self::FallbackCredit20260601,
        Self::Resumption,
        Self::ContextManagement,
        Self::CompactThreshold,
        Self::CompactOnDemand,
        Self::MidConversationOutputConfig,
        Self::MidConversationSystemClearAt,
        Self::InlineTools,
        Self::MidConversationToolChanges,
        Self::TaskBudgets,
        Self::ThinkingBindingControls,
        Self::ThinkingDisplayTitles,
        Self::ThinkingDisplayUpdates,
        Self::ThinkingTokenCount,
        Self::Output300k,
        Self::MessageThreads,
        Self::McpClient20251120,
        Self::McpClient20260915,
        Self::McpClient20261121,
        Self::AdvisorTool,
        Self::ComputerUse20251124,
        Self::ComputerUse20250124,
        Self::UserProfilesBilling,
    ];

    /// The flag's id as it is sent in the header.
    pub fn name(&self) -> &str {
        match self {
            Self::InterleavedThinking => "interleaved-thinking-2025-05-14",
            Self::FastMode => "fast-mode-2026-02-01",
            Self::ServerSideFallback => "server-side-fallback-2026-07-01",
            Self::ServerSideFallback20260601 => {
                "server-side-fallback-2026-06-01"
            }
            Self::FallbackCredit => "fallback-credit-2026-07-01",
            Self::FallbackCredit20260601 => "fallback-credit-2026-06-01",
            Self::Resumption => "resumption-2026-10-08",
            Self::ContextManagement => "context-management-2025-06-27",
            Self::CompactThreshold => "compact-2026-01-12",
            Self::CompactOnDemand => "compact-2026-09-04",
            Self::MidConversationOutputConfig => {
                "mid-conversation-output-config-2026-07-01"
            }
            Self::MidConversationSystemClearAt => {
                "mid-conversation-system-clear-at-2026-08-21"
            }
            Self::InlineTools => "inline-tools-2026-09-15",
            Self::MidConversationToolChanges => {
                "mid-conversation-tool-changes-2026-07-01"
            }
            Self::TaskBudgets => "task-budgets-2026-03-13",
            Self::ThinkingBindingControls => {
                "thinking-binding-controls-2026-08-01"
            }
            Self::ThinkingDisplayTitles => "thinking-display-titles-2026-12-01",
            Self::ThinkingDisplayUpdates => {
                "thinking-display-updates-2026-08-18"
            }
            Self::ThinkingTokenCount => "thinking-token-count-2026-05-13",
            Self::Output300k => "output-300k-2026-03-24",
            Self::MessageThreads => "message-threads-2026-08-12",
            Self::McpClient20251120 => "mcp-client-2025-11-20",
            Self::McpClient20260915 => "mcp-client-2026-09-15",
            Self::McpClient20261121 => "mcp-client-2026-11-21",
            Self::AdvisorTool => "advisor-tool-2026-03-01",
            Self::ComputerUse20251124 => "computer-use-2025-11-24",
            Self::ComputerUse20250124 => "computer-use-2025-01-24",
            Self::UserProfilesBilling => "user-profiles-billing-2026-10-01",
            Self::Custom(name) => name,
        }
    }
}

impl std::fmt::Display for Beta {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl<T> From<T> for Beta
where
    T: Into<Cow<'static, str>>,
{
    fn from(name: T) -> Self {
        let name = name.into();
        Self::KNOWN
            .iter()
            .find(|known| known.name() == name)
            .cloned()
            .unwrap_or(Self::Custom(name))
    }
}

impl PartialEq for Beta {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

impl Eq for Beta {}

impl PartialOrd for Beta {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Beta {
    fn cmp(&self, other: &Self) -> Ordering {
        self.name().cmp(other.name())
    }
}

impl std::hash::Hash for Beta {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name().hash(state)
    }
}

/// The flags of one header value: `beta`'s [`name`](Beta::name) split at
/// commas and trimmed, so a comma-separated list adds each of its flags.
#[cfg(feature = "client")]
pub(crate) fn flags(beta: Beta) -> impl Iterator<Item = Beta> {
    let names: Vec<String> = beta
        .name()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    names.into_iter().map(Beta::from)
}

/// The `anthropic-beta` header value for `betas`: their ids in order,
/// comma-separated in one header (every platform reads that form). `None`
/// when there are none, so that no header is sent.
#[cfg(feature = "client")]
pub(crate) fn header(betas: &BTreeSet<Beta>) -> Option<String> {
    (!betas.is_empty())
        .then(|| betas.iter().map(Beta::name).collect::<Vec<_>>().join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_names_a_known_flag_or_a_custom_one() {
        assert!(matches!(
            Beta::from("interleaved-thinking-2025-05-14"),
            Beta::InterleavedThinking
        ));
        assert!(matches!(
            Beta::from(String::from("some-feature-2026-01-01")),
            Beta::Custom(name) if name == "some-feature-2026-01-01"
        ));
    }

    #[test]
    fn every_known_flag_round_trips_through_its_name() {
        for known in Beta::KNOWN {
            assert!(!matches!(known, Beta::Custom(_)));
            assert_eq!(&Beta::from(known.name().to_owned()), known);
            assert_eq!(known.to_string(), known.name());
        }
    }

    #[test]
    fn a_custom_spelling_of_a_known_flag_is_the_same_flag() {
        let custom = Beta::Custom("interleaved-thinking-2025-05-14".into());
        assert_eq!(custom, Beta::InterleavedThinking);
        let set: BTreeSet<Beta> =
            [custom, Beta::InterleavedThinking].into_iter().collect();
        assert_eq!(set.len(), 1);
    }

    #[cfg(feature = "client")]
    #[test]
    fn the_header_is_sorted_deduplicated_and_absent_when_empty() {
        assert_eq!(header(&BTreeSet::new()), None);
        let set: BTreeSet<Beta> = ["zeta-2026-01-01", "alpha-2026-01-01"]
            .into_iter()
            .map(Beta::from)
            .chain([Beta::InterleavedThinking, Beta::from("zeta-2026-01-01")])
            .collect();
        assert_eq!(
            header(&set).as_deref(),
            Some(
                "alpha-2026-01-01,interleaved-thinking-2025-05-14,\
                 zeta-2026-01-01"
            )
        );
    }

    #[cfg(feature = "client")]
    #[test]
    fn a_comma_separated_list_is_split_into_its_flags() {
        let split: Vec<Beta> =
            flags(Beta::from(" b-2026-01-01, a-2026-01-01 ,,")).collect();
        assert_eq!(
            split,
            [Beta::from("b-2026-01-01"), Beta::from("a-2026-01-01")]
        );
    }
}
