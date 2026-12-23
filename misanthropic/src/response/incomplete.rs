use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::{
    prompt::{Citation, message::Block},
    tool::Caller,
};

/// The block a [resumable] response stopped inside, in
/// [`Message::incomplete_content`]. To show, never to send back: the
/// [`ResumptionToken`] stands for it.
///
/// [resumable]: crate::Prompt::resumable
/// [`Message::incomplete_content`]: super::Message::incomplete_content
/// [`ResumptionToken`]: crate::prompt::ResumptionToken
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum IncompleteBlock {
    /// Part of a [`Block::Text`].
    #[serde(rename = "incomplete_text")]
    #[non_exhaustive]
    Text {
        /// The text so far.
        #[cfg_attr(feature = "json-schema", schemars(with = "String"))]
        text: crate::CowStr,
        /// Its citations so far.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        citations: Option<Vec<Citation>>,
    },
    /// Part of a [`Block::Thought`], which has no signature yet.
    #[serde(rename = "incomplete_thinking")]
    #[non_exhaustive]
    Thought {
        /// The thought so far.
        #[serde(rename = "thinking")]
        thought: Cow<'static, str>,
    },
    /// Part of a [`Block::ToolUse`]. Never run it.
    #[serde(rename = "incomplete_tool_use")]
    #[non_exhaustive]
    ToolUse {
        /// The call's id.
        #[serde(rename = "tool_use_id")]
        id: Cow<'static, str>,
        /// The tool's name.
        name: Cow<'static, str>,
        /// The toolset the tool belongs to, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        toolset_name: Option<Cow<'static, str>>,
        /// The input so far: it can be empty or invalid JSON.
        partial_json: Cow<'static, str>,
        /// Who made the call.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller: Option<Caller>,
    },
    /// Part of a [`Block::ServerToolUse`].
    #[serde(rename = "incomplete_server_tool_use")]
    #[non_exhaustive]
    ServerToolUse {
        /// The call's id.
        #[serde(rename = "tool_use_id")]
        id: Cow<'static, str>,
        /// The tool's name.
        name: Cow<'static, str>,
        /// The input so far: it can be empty or invalid JSON.
        partial_json: Cow<'static, str>,
        /// Who made the call.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller: Option<Caller>,
    },
    /// Part of a [`Block::McpToolUse`]. From the reference; not yet captured.
    #[serde(rename = "incomplete_mcp_tool_use")]
    #[non_exhaustive]
    McpToolUse {
        /// The call's id.
        #[serde(rename = "tool_use_id")]
        id: Cow<'static, str>,
        /// The tool's name, as its server lists it.
        name: Cow<'static, str>,
        /// The [`McpServer::name`](crate::tool::McpServer::name) called.
        server_name: Cow<'static, str>,
        /// The input so far: it can be empty or invalid JSON.
        partial_json: Cow<'static, str>,
    },
    /// A kind this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// For providers (see [`Message::builder`](super::Message::builder)) and
/// tests.
impl IncompleteBlock {
    /// A [`Text`](Self::Text) without citations.
    pub fn text(text: impl Into<crate::CowStr>) -> Self {
        Self::Text {
            text: text.into(),
            citations: None,
        }
    }

    /// A [`Thought`](Self::Thought).
    pub fn thought(thought: impl Into<Cow<'static, str>>) -> Self {
        Self::Thought {
            thought: thought.into(),
        }
    }

    /// A [`ToolUse`](Self::ToolUse) of no toolset, by no named caller.
    pub fn tool_use(
        id: impl Into<Cow<'static, str>>,
        name: impl Into<Cow<'static, str>>,
        partial_json: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::ToolUse {
            id: id.into(),
            name: name.into(),
            toolset_name: None,
            partial_json: partial_json.into(),
            caller: None,
        }
    }

    /// A [`ServerToolUse`](Self::ServerToolUse) by no named caller.
    pub fn server_tool_use(
        id: impl Into<Cow<'static, str>>,
        name: impl Into<Cow<'static, str>>,
        partial_json: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::ServerToolUse {
            id: id.into(),
            name: name.into(),
            partial_json: partial_json.into(),
            caller: None,
        }
    }

    /// An [`McpToolUse`](Self::McpToolUse) of a tool of the server
    /// `server_name`.
    pub fn mcp_tool_use(
        id: impl Into<Cow<'static, str>>,
        name: impl Into<Cow<'static, str>>,
        server_name: impl Into<Cow<'static, str>>,
        partial_json: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::McpToolUse {
            id: id.into(),
            name: name.into(),
            server_name: server_name.into(),
            partial_json: partial_json.into(),
        }
    }
}

impl IncompleteBlock {
    /// The first thing in the block this crate doesn't know, itself included.
    pub(crate) fn unknown(&self) -> Option<super::UnknownError> {
        match self {
            Self::Other(raw) => Some(super::UnknownError::Block {
                kind: super::unknown::kind_of(raw),
            }),
            Self::Text { citations, .. } => {
                citations.iter().flatten().find_map(Citation::unknown)
            }
            Self::ToolUse { caller, .. }
            | Self::ServerToolUse { caller, .. } => caller.as_ref()?.unknown(),
            Self::Thought { .. } | Self::McpToolUse { .. } => None,
        }
    }

    /// What `block` is when the response stops inside it, given the
    /// `partial_json` streamed for a call's input. `None` for a block the
    /// API doesn't show the part of, like a redacted thought.
    pub(crate) fn new(block: Block, partial_json: String) -> Option<Self> {
        Some(match block {
            Block::Text {
                text, citations, ..
            } => Self::Text { text, citations },
            Block::Thought { thought, .. } => Self::Thought { thought },
            Block::ToolUse { call } => Self::ToolUse {
                id: call.id,
                name: call.name,
                toolset_name: call.toolset_name,
                partial_json: partial_json.into(),
                caller: call.caller,
            },
            Block::ServerToolUse { call } => Self::ServerToolUse {
                id: call.id,
                name: call.name,
                partial_json: partial_json.into(),
                caller: call.caller,
            },
            Block::McpToolUse { call, server_name } => Self::McpToolUse {
                id: call.id,
                name: call.name,
                server_name,
                partial_json: partial_json.into(),
            },
            // Its opening and its deltas, under its own `type`.
            Block::Other(block) => {
                Self::Other(serde_json::to_value(block).ok()?)
            }
            _ => return None,
        })
    }
}
