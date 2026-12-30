//! Tools offered and withdrawn partway through a conversation, which leaves
//! [`Prompt::tools`], and so the cached prefix, as it is: what a
//! [`Block::ToolAddition`] and a [`Block::ToolRemoval`] name. The way in is
//! [`SystemMessage::add_tool`]. See [mid-conversation tool changes].
//!
//! [`Prompt::tools`]: crate::Prompt::tools
//! [`Block::ToolAddition`]: super::message::Block::ToolAddition
//! [`Block::ToolRemoval`]: super::message::Block::ToolRemoval
//! [`SystemMessage::add_tool`]: super::SystemMessage::add_tool
//! [mid-conversation tool changes]: <https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages#mid-conversation-tool-changes>

use std::borrow::Cow;

use serde::{Deserialize, Deserializer, Serialize};

use super::message::{Block, CacheControl, Content, SystemMessage};
use crate::{
    response::{UnknownError, unknown::kind_of},
    tool::{MethodDef, ServerMethodDef},
};

/// What a [`Block::ToolAddition`] offers the model: a tool defined on the spot
/// (anything [`Prompt::add_tool`] takes), or one there already, by its name.
///
/// ```
/// use misanthropic::{prompt::ToolOffer, tool::{CustomMethodDef, WebSearch}};
///
/// let known = ToolOffer::from("get_weather");
/// let new = ToolOffer::from(CustomMethodDef::simple("ping", "Ping it."));
/// let server = ToolOffer::from(WebSearch::latest());
/// # assert_eq!(server.name(), Some("web_search"));
/// ```
///
/// [`Prompt::add_tool`]: crate::Prompt::add_tool
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum ToolOffer {
    /// A definition, as in [`Prompt::tools`]. It replaces an earlier one of
    /// that name, from here on. Needs [`Beta::InlineTools`].
    ///
    /// The computer and browser use tools can't be defined so. An
    /// [`McpToolset`] can: it adds the tools of one of the
    /// [`Prompt::mcp_servers`], and needs an MCP client flag too.
    ///
    /// [`McpToolset`]: crate::tool::McpToolset
    /// [`Prompt::mcp_servers`]: crate::Prompt#structfield.mcp_servers
    /// [`Prompt::tools`]: crate::Prompt::tools
    /// [`Beta::InlineTools`]: crate::Beta::InlineTools
    #[serde(rename = "tool_definition")]
    #[non_exhaustive]
    Definition {
        /// The tool.
        definition: Box<MethodDef>,
    },
    /// A tool of [`Prompt::tools`], declared with
    /// [`defer_loading`](crate::tool::CustomMethodDef::defer_loading) or
    /// removed since, or one defined earlier in the conversation.
    ///
    /// [`Prompt::tools`]: crate::Prompt::tools
    #[serde(untagged)]
    Known(ToolTarget),
}

/// The wire shape [`ToolOffer`]'s `Deserialize` tries.
#[derive(Deserialize)]
#[serde(tag = "type")]
enum OfferRepr {
    #[serde(rename = "tool_definition")]
    Definition { definition: Box<MethodDef> },
    #[serde(untagged)]
    Known(ToolTarget),
}

impl<'de> Deserialize<'de> for ToolOffer {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let offer = match OfferRepr::deserialize(&value) {
            Ok(OfferRepr::Definition { definition }) => {
                Self::Definition { definition }
            }
            Ok(OfferRepr::Known(target)) => Self::Known(target),
            Err(error) => return Err(serde::de::Error::custom(error)),
        };
        // A compaction's signature covers the definitions in it, down to a
        // redundant `"type": "custom"` (probed 2026-12-23): one that a
        // `MethodDef` would change is kept as it came.
        let kept = serde_json::to_value(&offer).is_ok_and(|v| v == value);
        Ok(match kept {
            true => offer,
            false => Self::Known(ToolTarget::Other(value)),
        })
    }
}

/// By its JSON: a [`MethodDef`] has no `Hash` of its own.
impl std::hash::Hash for ToolOffer {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // Can't fail: a definition has only string keys.
        serde_json::to_value(self).unwrap_or_default().hash(state);
    }
}

/// Whether a tool is deferred, and so takes no cache breakpoint.
pub(super) fn is_deferred(tool: &MethodDef) -> bool {
    #[derive(Deserialize)]
    struct Deferral {
        #[serde(default)]
        defer_loading: Option<bool>,
    }

    match tool {
        MethodDef::Custom(tool) => tool.defer_loading == Some(true),
        // Each server tool has a config of its own.
        MethodDef::Server(tool) => serde_json::to_value(tool)
            .and_then(serde_json::from_value::<Deferral>)
            .is_ok_and(|tool| tool.defer_loading == Some(true)),
    }
}

impl ToolOffer {
    /// The name the model calls the tool by. `None` for an MCP server's, whose
    /// name for the model the API makes up, or a shape this crate doesn't
    /// know.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Definition { definition } => match &**definition {
                MethodDef::Server(ServerMethodDef::McpToolset(_)) => None,
                definition => Some(definition.name()),
            },
            Self::Known(target) => target.name(),
        }
    }

    /// What this crate doesn't know in it, if anything.
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        match self {
            Self::Definition { .. } => None,
            Self::Known(target) => target.unknown(),
        }
    }

    /// The definition, if it is defined here.
    pub fn definition(&self) -> Option<&MethodDef> {
        match self {
            Self::Definition { definition } => Some(definition),
            Self::Known(_) => None,
        }
    }

    /// The fields of a definition that is kept as it came.
    fn raw(&self) -> Option<&serde_json::Map<String, serde_json::Value>> {
        match self {
            Self::Known(ToolTarget::Other(offer)) => {
                offer.get("definition")?.as_object()
            }
            _ => None,
        }
    }

    /// The definition's own cache breakpoint.
    pub(super) fn cache_control(&self) -> Option<&CacheControl> {
        use super::message::CacheTtl;

        if let Some(definition) = self.definition() {
            return definition.cache_control();
        }
        let marker = self.raw()?.get("cache_control")?;
        if marker.is_null() {
            return None;
        }
        // One of the few there can be, as there is none here to borrow. A
        // marker that doesn't parse is a marker, of the default length.
        match serde_json::from_value(marker.clone()) {
            Ok(CacheControl::Ephemeral {
                ttl: Some(CacheTtl::OneHour),
            }) => Some(&CacheControl::Ephemeral {
                ttl: Some(CacheTtl::OneHour),
            }),
            _ => Some(&CacheControl::Ephemeral { ttl: None }),
        }
    }

    /// Whether it defines a deferred tool, which takes no cache breakpoint.
    pub(super) fn is_deferred(&self) -> bool {
        self.definition().is_some_and(is_deferred)
            || self.raw().is_some_and(|definition| {
                definition.get("defer_loading") == Some(&true.into())
            })
    }

    /// Take the definition's cache breakpoint away, returning whether it had
    /// one.
    pub(super) fn uncache(&mut self) -> bool {
        // `retain`, as `remove` would change the order of the other keys.
        let strip = |definition: &mut serde_json::Value| {
            if let Some(definition) = definition.as_object_mut() {
                definition.retain(|key, _| key != "cache_control");
            }
        };

        if self.cache_control().is_none() {
            return false;
        }
        match self {
            Self::Definition { definition } => match definition.as_mut() {
                MethodDef::Custom(tool) => tool.cache_control = None,
                // Each server tool has a config of its own.
                server => {
                    let bare =
                        serde_json::to_value(&*server).and_then(|mut v| {
                            strip(&mut v);
                            serde_json::from_value(v)
                        });
                    if let Ok(bare) = bare {
                        *server = bare;
                    }
                }
            },
            Self::Known(ToolTarget::Other(offer)) => {
                offer.get_mut("definition").into_iter().for_each(strip);
            }
            Self::Known(_) => {}
        }
        true
    }
}

/// The tool's name, for a person to read.
impl std::fmt::Display for ToolOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Definition { definition } => match &**definition {
                MethodDef::Server(ServerMethodDef::McpToolset(toolset)) => {
                    write!(f, "{}/*", toolset.mcp_server_name)
                }
                definition => f.write_str(definition.name()),
            },
            Self::Known(target) => target.fmt(f),
        }
    }
}

impl<T> From<T> for ToolOffer
where
    T: Into<MethodDef>,
{
    fn from(tool: T) -> Self {
        Self::Definition {
            definition: Box::new(tool.into()),
        }
    }
}

impl From<ToolTarget> for ToolOffer {
    fn from(target: ToolTarget) -> Self {
        Self::Known(target)
    }
}

impl From<&'static str> for ToolOffer {
    fn from(name: &'static str) -> Self {
        Self::Known(name.into())
    }
}

impl From<String> for ToolOffer {
    fn from(name: String) -> Self {
        Self::Known(name.into())
    }
}

/// A tool the conversation has already, by name: what a
/// [`Block::ToolRemoval`] withdraws. A string names a tool by the name the
/// model calls it by.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum ToolTarget {
    /// One tool. Not one of an MCP server's, whose names the API makes up:
    /// see [`McpTool`](Self::McpTool).
    ///
    /// Unlike a [`Block::ToolReference`], which has the same `type` on the
    /// wire, this names the tool in `name`.
    #[serde(rename = "tool_reference")]
    #[non_exhaustive]
    Tool {
        /// The [`name`](MethodDef::name) of the tool.
        name: Cow<'static, str>,
    },
    /// One tool of an MCP server. Needs an MCP client flag too.
    #[serde(rename = "mcp_tool_reference")]
    #[non_exhaustive]
    McpTool {
        /// The [`McpServer::name`](crate::tool::McpServer::name).
        server_name: Cow<'static, str>,
        /// The [`McpTool::name`](crate::tool::McpTool::name) on that server.
        name: Cow<'static, str>,
    },
    /// Every tool of an MCP server. Needs an MCP client flag too.
    #[serde(rename = "mcp_toolset_reference")]
    #[non_exhaustive]
    McpToolset {
        /// The [`McpServer::name`](crate::tool::McpServer::name).
        server_name: Cow<'static, str>,
    },
    /// A reference this crate doesn't know, or a definition it would change,
    /// kept so it round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

impl ToolTarget {
    /// The tool `name` of the MCP server `server_name`.
    pub fn mcp_tool(
        server_name: impl Into<Cow<'static, str>>,
        name: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::McpTool {
            server_name: server_name.into(),
            name: name.into(),
        }
    }

    /// Every tool of the MCP server `server_name`.
    pub fn mcp_toolset(server_name: impl Into<Cow<'static, str>>) -> Self {
        Self::McpToolset {
            server_name: server_name.into(),
        }
    }

    /// What this crate doesn't know in it, if anything: not what is kept raw
    /// only because the typed form would change it.
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        let Self::Other(raw) = self else {
            return None;
        };
        let known = matches!(
            OfferRepr::deserialize(raw),
            Ok(OfferRepr::Definition { .. })
                | Ok(OfferRepr::Known(
                    Self::Tool { .. }
                        | Self::McpTool { .. }
                        | Self::McpToolset { .. }
                ))
        );
        // A definition's own `type` says more, if it has one.
        let definition =
            raw.get("definition").filter(|d| d["type"].is_string());
        (!known).then(|| UnknownError::ToolChange {
            kind: kind_of(definition.unwrap_or(raw)),
        })
    }

    /// The name the model calls the tool by, if this names one so.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Tool { name } => Some(name),
            Self::McpTool { .. } | Self::McpToolset { .. } => None,
            // A definition kept as it came has its name all the same.
            Self::Other(value) => {
                value.get("definition")?.get("name")?.as_str()
            }
        }
    }
}

/// The tool's name, for a person to read: an MCP server's as
/// `server/name`, all of them as `server/*`.
impl std::fmt::Display for ToolTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::McpTool { server_name, name } => {
                write!(f, "{server_name}/{name}")
            }
            Self::McpToolset { server_name } => write!(f, "{server_name}/*"),
            Self::Tool { name } => f.write_str(name),
            Self::Other(value) => {
                // Can't panic: a `Value` gives `Null` for a key it lacks.
                let server = &value["definition"]["mcp_server_name"];
                match (self.name(), server.as_str()) {
                    (Some(name), _) => f.write_str(name),
                    (None, Some(server)) => write!(f, "{server}/*"),
                    (None, None) => f.write_str("unknown"),
                }
            }
        }
    }
}

impl<T> From<T> for ToolTarget
where
    T: Into<Cow<'static, str>>,
{
    fn from(name: T) -> Self {
        Self::Tool { name: name.into() }
    }
}

/// One of a [`Block::Compaction`]'s `tool_changes`. The block's signature
/// covers each as it came, so one that a [`Block`] would change in any way,
/// or of a kind this crate doesn't know, is kept raw.
///
/// Raw means as JSON values are kept: an integer past 64 bits is the nearest
/// float, before this crate sees it.
#[derive(Clone, Debug, Serialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
#[non_exhaustive]
pub enum ToolChange {
    /// A [`Block::ToolAddition`] or [`Block::ToolRemoval`].
    Known(Block),
    /// Any other, as it came. See [`Self::to_block`].
    Other(serde_json::Value),
}

impl<'de> Deserialize<'de> for ToolChange {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let known = Block::deserialize(&value).ok().filter(|block| {
            block.is_tool_change()
                && serde_json::to_value(block).is_ok_and(|v| v == value)
        });
        Ok(known.map_or(Self::Other(value), Self::Known))
    }
}

impl ToolChange {
    /// What this crate doesn't know in it, if anything: its kind, or its
    /// tool. Not what is kept raw only because the typed form would change it.
    pub(crate) fn unknown(&self) -> Option<UnknownError> {
        match (self, self.to_block()) {
            (_, Some(block)) => block.unknown(),
            (Self::Other(raw), None) => {
                Some(UnknownError::ToolChange { kind: kind_of(raw) })
            }
            (Self::Known(_), None) => None,
        }
    }

    /// The change as a block for a [`SystemMessage`], to make it again. For
    /// an [`Other`](Self::Other), what a [`Block`] holds of it; `None` if
    /// this crate doesn't know its kind.
    pub fn to_block(&self) -> Option<Block> {
        match self {
            Self::Known(block) => Some(block.clone()),
            Self::Other(value) => {
                Block::deserialize(value).ok().filter(Block::is_tool_change)
            }
        }
    }
}

impl Block {
    /// A [`ToolAddition`](Block::ToolAddition) block.
    pub fn tool_addition(tool: impl Into<ToolOffer>) -> Self {
        Self::ToolAddition {
            tool: tool.into(),
            cache_control: None,
        }
    }

    /// A [`ToolRemoval`](Block::ToolRemoval) block.
    pub fn tool_removal(tool: impl Into<ToolTarget>) -> Self {
        Self::ToolRemoval {
            tool: tool.into(),
            cache_control: None,
        }
    }

    /// Whether this offers or withdraws a tool.
    pub fn is_tool_change(&self) -> bool {
        self.is_tool_addition() || self.is_tool_removal()
    }
}

impl SystemMessage {
    /// A message that offers the model a tool from here on: one defined on
    /// the spot, or by its name one of [`Prompt::tools`] that was deferred or
    /// [removed](Self::remove_tool). Needs [`Beta::InlineTools`].
    ///
    /// Changing [`Prompt::tools`] itself loses the whole prompt cache; this
    /// keeps it. So leave that as it was sent, and every message too.
    ///
    /// ```
    /// use misanthropic::{Prompt, prompt::SystemMessage, tool::CustomMethodDef};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut prompt = Prompt::default()
    ///     .add_tool(CustomMethodDef::simple("get_weather", "Get the weather."))
    ///     .add_message(misanthropic::prompt::UserMessage::from(
    ///         "How many orders shipped yesterday?",
    ///     ))?;
    ///
    /// // The user has just connected a database.
    /// let query = CustomMethodDef::builder("db_query")
    ///     .description("Run a read-only SQL query.")
    ///     .string_param("sql", "The query.", true)
    ///     .build()?;
    /// prompt.push_message(
    ///     SystemMessage::add_tool(query).without_tool("get_weather"),
    /// )?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A tool you know of from the start belongs in [`Prompt::tools`],
    /// deferred if need be. At least one there must not be, unless the
    /// conversation adds one so.
    ///
    /// The API takes a tool change only in a system message that isn't
    /// [turn-scoped](Self::is_turn_scoped), and not right after a [paused]
    /// turn: [turn order] holds the second.
    ///
    /// [`Prompt::tools`]: crate::Prompt::tools
    /// [`Beta::InlineTools`]: crate::Beta::InlineTools
    /// [paused]: crate::response::Disposition::Paused
    /// [turn order]: crate::prompt::TurnOrderError::ToolChangeAfterPause
    pub fn add_tool(tool: impl Into<ToolOffer>) -> Self {
        Self::from(Content(vec![Block::tool_addition(tool)]))
    }

    /// A message that withdraws a tool from here on, by its name. Needs
    /// [`Beta::InlineTools`]. See [`Self::add_tool`].
    ///
    /// [`Beta::InlineTools`]: crate::Beta::InlineTools
    pub fn remove_tool(tool: impl Into<ToolTarget>) -> Self {
        Self::from(Content(vec![Block::tool_removal(tool)]))
    }

    /// [`Self::add_tool`] along with the rest of this message.
    pub fn with_tool(mut self, tool: impl Into<ToolOffer>) -> Self {
        self.content.push(Block::tool_addition(tool));
        self
    }

    /// [`Self::remove_tool`] along with the rest of this message.
    pub fn without_tool(mut self, tool: impl Into<ToolTarget>) -> Self {
        self.content.push(Block::tool_removal(tool));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Prompt,
        prompt::{
            Breakpoint, CacheError, ClearAt, TurnOrderError,
            index::BlockIndex,
            message::{Message, Role},
        },
        tool::{CustomMethodDef, WebSearch},
        utils::roundtrip,
    };

    fn query() -> CustomMethodDef {
        CustomMethodDef::builder("db_query")
            .description("Run a read-only SQL query.")
            .schema(serde_json::json!({
                "type": "object",
                "properties": { "sql": { "type": "string" } },
                "required": ["sql"],
            }))
            .build()
            .unwrap()
    }

    fn messages(request: &str) -> Vec<serde_json::Value> {
        let request: serde_json::Value = serde_json::from_str(request).unwrap();
        request["messages"].as_array().unwrap().clone()
    }

    /// The bodies the API took (Haiku 5.5, 2026-12-23) are what the crate
    /// writes, and read back typed.
    #[test]
    fn requests_as_captured() {
        let wire = messages(include_str!(
            "../../test/data/requests/tool_changes.json"
        ));
        let change =
            SystemMessage::add_tool(query()).without_tool("get_weather");
        assert_eq!(serde_json::to_value(&change).unwrap(), wire[1]);
        let back: SystemMessage =
            serde_json::from_value(wire[1].clone()).unwrap();
        assert_eq!(back, change);

        let wire = messages(include_str!(
            "../../test/data/requests/tool_addition_reference.json"
        ));
        let change = SystemMessage::add_tool("db_query");
        assert_eq!(serde_json::to_value(&change).unwrap(), wire[1]);
    }

    /// From the docs: these need an MCP server to try.
    #[test]
    fn mcp_references() {
        for (target, wire) in [
            (
                ToolTarget::mcp_tool("calendar", "list"),
                r#"{"type":"mcp_tool_reference","server_name":"calendar",
                    "name":"list"}"#,
            ),
            (
                ToolTarget::mcp_toolset("calendar"),
                r#"{"type":"mcp_toolset_reference",
                    "server_name":"calendar"}"#,
            ),
        ] {
            assert_eq!(roundtrip::<ToolTarget>(wire), target);
            assert_eq!(roundtrip::<ToolOffer>(wire), target.into());
        }
    }

    /// A server's toolset is a definition like any other, typed where that is
    /// exact and raw where it isn't, also in a signed compaction. The first
    /// is the docs' example.
    #[test]
    fn an_mcp_toolset_is_a_definition() {
        use crate::tool::McpToolset;

        let wire = |more: &str| {
            format!(
                r#"{{"type":"tool_addition","tool":{{"type":"tool_definition",
                "definition":{{"type":"mcp_toolset",
                "mcp_server_name":"calendar"{more}}}}}}}"#
            )
        };
        let all = McpToolset::new("calendar");
        for (json, typed) in [
            (wire(""), Some(all.clone())),
            (
                wire(
                    r#","default_config":{"enabled":false},
                    "configs":{"list":{"enabled":true}}"#,
                ),
                Some(all.allow(["list"])),
            ),
            (wire(r#","configs":null"#), None),
            (wire(r#","default_config":{"new":1}"#), None),
        ] {
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();
            let change: ToolChange = serde_json::from_str(&json).unwrap();
            assert_eq!(serde_json::to_value(&change).unwrap(), value);
            assert!(change.unknown().is_none(), "{json}");

            let Some(Block::ToolAddition { tool, .. }) = change.to_block()
            else {
                panic!("{change:?}");
            };
            let expected = typed.map(|toolset| Box::new(toolset.into()));
            assert_eq!(tool.definition(), expected.as_deref());
            // The API makes up the names the model sees.
            assert_eq!(tool.name(), None);
            assert_eq!(tool.to_string(), "calendar/*");
        }
    }

    /// A definition comes back typed, unless that would change it: the
    /// block's signature covers it, down to a redundant `type` (Haiku 5.5,
    /// 2026-12-23).
    #[test]
    fn a_compaction_keeps_its_definitions_as_they_came() {
        let offers = |fixture: &str| -> Vec<ToolChange> {
            match roundtrip(fixture) {
                Block::Compaction { tool_changes, .. } => tool_changes.unwrap(),
                other => panic!("{other:?}"),
            }
        };
        let response: crate::response::Message = roundtrip(include_str!(
            "../../test/data/context/compact_tool_definition.response.json"
        ));
        let Block::Compaction { tool_changes, .. } = &response.inner.content[0]
        else {
            panic!("{response:?}");
        };
        let changes = [
            Block::tool_removal("get_weather"),
            Block::tool_addition(query()),
        ]
        .map(ToolChange::Known);
        assert_eq!(tool_changes.as_deref().unwrap(), changes);

        let [ToolChange::Known(Block::ToolAddition { tool, .. })] = &offers(
            include_str!("../../test/data/context/compaction_custom_type.json"),
        )[..] else {
            panic!("one addition");
        };
        assert!(matches!(tool, ToolOffer::Known(ToolTarget::Other(_))));
        assert_eq!(tool.name(), Some("db_query"));
    }

    /// What a `Block` would drop, change or refuse in a signed block stays as
    /// it came, and leaves the rest of it readable.
    #[test]
    fn a_change_is_never_altered() {
        const REF: &str = r#""tool":{"type":"tool_reference","name":"q"}"#;
        for (change, block) in [
            // An unknown key in the reference, one beside it, and a `null`.
            (
                r#"{"type":"tool_removal",
                    "tool":{"type":"tool_reference","name":"q","x":1}}"#
                    .to_string(),
                true,
            ),
            (format!(r#"{{"type":"tool_removal",{REF},"x":1}}"#), true),
            (
                format!(
                    r#"{{"type":"tool_addition",{REF},
                    "cache_control":null}}"#
                ),
                true,
            ),
            // Kinds that are new, or that don't belong here.
            (format!(r#"{{"type":"tool_update",{REF}}}"#), false),
            (r#"{"type":"text","text":"hi"}"#.to_string(), false),
            ("7".to_string(), false),
        ] {
            let json = format!(
                r#"{{"type":"compaction","content":"c","signature":"c2ln",
                    "tool_changes":[{change},{{"type":"tool_removal",{REF}}}]}}"#
            );
            let wire: serde_json::Value = serde_json::from_str(&json).unwrap();
            let read: Block = serde_json::from_str(&json).unwrap();
            let sent = serde_json::to_value(&read).unwrap();
            // Strictly: `roundtrip` lets a `null` go.
            assert_eq!(sent["tool_changes"], wire["tool_changes"]);
            let Block::Compaction {
                tool_changes: Some(changes),
                ..
            } = read
            else {
                panic!("{json}");
            };
            let [ToolChange::Other(_), known @ ToolChange::Known(_)] =
                &changes[..]
            else {
                panic!("{changes:?}");
            };
            assert_eq!(known.to_block(), Some(Block::tool_removal("q")));
            assert_eq!(changes[0].to_block().is_some(), block, "{change}");
        }
    }

    /// An integer past 64 bits is a float before it gets here, as in any JSON
    /// value. From then on it stays the same.
    #[test]
    fn a_number_stays_what_it_is_read_as() {
        let json = r#"{"type":"tool_addition","tool":{"type":"tool_definition",
            "definition":{"name":"q","description":"d","input_schema":{
                "type":"object","properties":{"n":{
                    "maximum":123456789012345678901234567890,
                    "minimum":1.0,"multipleOf":1e2}}}}}}"#;
        let once: ToolChange = serde_json::from_str(json).unwrap();
        let sent = serde_json::to_string(&once).unwrap();
        assert!(sent.contains("1.2345678901234568e+29"), "{sent}");
        let twice: ToolChange = serde_json::from_str(&sent).unwrap();
        assert_eq!(serde_json::to_string(&twice).unwrap(), sent);
        assert_eq!(once, twice);
    }

    /// Probed on `count_tokens` (Haiku 5.5, 2026-12-23): a paused turn takes
    /// a note, but no tool change, nor one after the note.
    #[test]
    fn not_right_after_a_paused_turn() {
        let paused: Message = serde_json::from_str(
            r#"{"role":"assistant","content":[
                {"type":"server_tool_use","id":"srvtoolu_1",
                 "name":"tool_search_tool_regex","input":{"pattern":"w"}},
                {"type":"tool_search_tool_result","tool_use_id":"srvtoolu_1",
                 "content":{"type":"tool_search_tool_search_result",
                            "tool_references":[]}}]}"#,
        )
        .unwrap();
        let prompt = Prompt::user("Find a tool.").add_message(paused).unwrap();
        let note = || SystemMessage::from("Be brief.");
        let change = || SystemMessage::remove_tool("get_weather");

        for (turns, legal) in [
            (vec![note()], true),
            (vec![change()], false),
            (vec![note(), change()], false),
            (vec![note().without_tool("get_weather")], false),
        ] {
            let all = prompt.clone().add_messages(turns.clone());
            let each = turns
                .into_iter()
                .try_fold(prompt.clone(), Prompt::add_message);
            for result in [all, each] {
                match result {
                    Ok(_) => assert!(legal),
                    Err(TurnOrderError::ToolChangeAfterPause { .. }) => {
                        assert!(!legal)
                    }
                    Err(other) => panic!("{other}"),
                }
            }
        }

        // `seat` holds one back, and what came after it, until it may go.
        let mut seated = prompt;
        let mut pending = vec![];
        let outcome = seated.seat_with(change(), &mut pending).unwrap();
        assert!(!outcome.advanced());
        seated.seat_with(note(), &mut pending).unwrap();
        assert_eq!(seated.messages.len(), 2);
        seated
            .seat_with((Role::Assistant, "Found."), &mut pending)
            .unwrap();
        seated
            .seat_with((Role::User, "Go on."), &mut pending)
            .unwrap();
        assert!(pending.is_empty());
        assert!(seated.messages[3].content[0].is_tool_change());
        seated.check_turn_order().unwrap();
    }

    /// Each case probed on `count_tokens` (Haiku 5.5, 2026-12-23).
    #[test]
    fn cache_breakpoints() {
        let at = |b| Breakpoint::Block(BlockIndex::Message((1, b)));
        let five = CacheControl::ephemeral;
        let hour = CacheControl::one_hour;
        let marked = |cache: CacheControl| {
            let mut tool = query();
            tool.cache_with(cache);
            tool
        };
        let prompt = |note: SystemMessage| {
            Prompt::user("Say OK.").add_message(note).unwrap()
        };

        // On the block, as on any other.
        let mut block = prompt(SystemMessage::add_tool(query())).cache();
        assert!(block.messages[1].content[0].is_cached());
        assert_eq!(block.check_cache(), Ok(()));

        // In the definition, it counts all the same, but not twice.
        let offered = SystemMessage::add_tool(marked(five()));
        let inside = prompt(offered.clone());
        assert_eq!(inside.cache_markers(), 1);
        let mut twice = inside.clone();
        if let Block::ToolAddition { cache_control, .. } =
            &mut twice.messages[1].content[0]
        {
            *cache_control = Some(five());
        }
        assert_eq!(
            twice.check_cache(),
            Err(CacheError::OnToolAndBlock { at: at(0) })
        );
        // So marking the block moves it, and unmarking takes it away.
        block = inside.clone().cache();
        assert_eq!(block.check_cache(), Ok(()));
        assert_eq!(block.cache_markers(), 1);
        for tool in [
            ToolOffer::from(marked(five())),
            ToolOffer::from(WebSearch::latest().cache()),
        ] {
            let mut block = Block::tool_addition(tool);
            assert!(block.uncache());
            assert!(!block.is_cached());
            assert!(block.cache_control().is_none());
        }

        // Order, and the budget.
        let later = offered.clone().without_tool("get_weather");
        let mut late = prompt(later);
        late.messages[1].content[1].cache_1h();
        assert_eq!(
            late.check_cache(),
            Err(CacheError::TtlOrder {
                earlier: at(0),
                later: at(1),
            })
        );
        let many =
            (0..4).fold(offered, |note, _| note.with_tool(marked(five())));
        assert_eq!(
            prompt(many).check_cache(),
            Err(CacheError::TooMany { found: 5 })
        );

        // The automatic slot has to match the block's marker, not the
        // definition's.
        let auto = |mut prompt: Prompt| {
            prompt.cache_control = Some(five());
            prompt.check_cache()
        };
        let mut block = prompt(SystemMessage::add_tool(query()));
        block.messages[1].content[0].cache_with(hour());
        assert_eq!(auto(block), Err(CacheError::AutoMismatch { at: at(0) }));
        let inside = prompt(SystemMessage::add_tool(marked(hour())));
        assert_eq!(auto(inside), Ok(()));

        // A deferred definition takes none.
        let mut deferred = query();
        deferred.defer_loading = Some(true);
        let deferred = SystemMessage::add_tool(deferred);
        assert_eq!(prompt(deferred).cache().cache_markers(), 0);
    }

    /// A definition kept as it came is held to the same rules as a typed one.
    #[test]
    fn cache_breakpoints_in_a_raw_definition() {
        // The `type` is what a `CustomMethodDef` doesn't keep.
        let offer = |extra: &str| -> ToolOffer {
            let offer: ToolOffer = serde_json::from_str(&format!(
                r#"{{"type":"tool_definition","definition":{{
                    "type":"custom","name":"q","description":"d",
                    "input_schema":{{"type":"object"}}{extra}}}}}"#
            ))
            .unwrap();
            assert!(offer.definition().is_none());
            offer
        };
        const FIVE: &str = r#","cache_control":{"type":"ephemeral"}"#;
        const HOUR: &str =
            r#","cache_control":{"type":"ephemeral","ttl":"1h"}"#;
        let at = |b| Breakpoint::Block(BlockIndex::Message((1, b)));
        let prompt = |offers: Vec<ToolOffer>| {
            let note: SystemMessage =
                offers.into_iter().map(Block::tool_addition).collect();
            Prompt::user("Say OK.").add_message(note).unwrap()
        };

        // Deferred: not marked, on the block or in the plan.
        let deferred = offer(r#","defer_loading":true"#);
        assert!(!Block::tool_addition(deferred.clone()).cache());
        assert_eq!(prompt(vec![deferred]).cache().cache_markers(), 0);

        // Marked inside and out.
        let mut twice = prompt(vec![offer(FIVE)]);
        if let Block::ToolAddition { cache_control, .. } =
            &mut twice.messages[1].content[0]
        {
            *cache_control = Some(CacheControl::ephemeral());
        }
        assert_eq!(
            twice.check_cache(),
            Err(CacheError::OnToolAndBlock { at: at(0) })
        );
        // Marking the block moves the definition's marker, and only that.
        let moved = prompt(vec![offer(FIVE)]).cache();
        assert_eq!(moved.check_cache(), Ok(()));
        assert_eq!(moved.cache_markers(), 1);
        let Block::ToolAddition { tool, .. } = &moved.messages[1].content[0]
        else {
            panic!("{moved:?}");
        };
        assert_eq!(*tool, offer(""));

        assert_eq!(
            prompt(vec![offer(FIVE); 5]).check_cache(),
            Err(CacheError::TooMany { found: 5 })
        );
        assert_eq!(
            prompt(vec![offer(FIVE), offer(HOUR)]).check_cache(),
            Err(CacheError::TtlOrder {
                earlier: at(0),
                later: at(1),
            })
        );
        let none = offer(r#","cache_control":null"#);
        assert_eq!(prompt(vec![none]).cache_markers(), 0);
    }

    /// The reply to a tool defined on the way is an ordinary one.
    #[test]
    fn captured_replies() {
        let reply: crate::response::Message = roundtrip(include_str!(
            "../../test/data/tool_changes/defined.response.json"
        ));
        assert_eq!(reply.tool_use().unwrap().name, "db_query");
        crate::utils::roundtrip_sse(include_str!(
            "../../test/data/tool_changes/defined.sse.stream.jsonl"
        ))
        .assert_round_trips();
    }

    /// Hidden unless the tool definitions are asked for.
    #[cfg(feature = "markdown")]
    #[test]
    fn rendered_where_it_happened() {
        use crate::markdown::{Options, ToMarkdown};

        let change = SystemMessage::add_tool(query())
            .with_tool(ToolTarget::mcp_toolset("calendar"))
            .without_tool("get_weather");
        assert!(change.content.to_string().is_empty());
        let options = Options {
            tools: true,
            ..Options::default()
        };
        let md = change.content.markdown_custom(options).unwrap().to_string();
        assert!(md.contains("**Tool added** (db_query)"), "{md}");
        assert!(md.contains("\"input_schema\""), "{md}");
        assert!(md.contains("**Tool added** (calendar/*)"), "{md}");
        assert!(md.contains("**Tool removed** (get_weather)"), "{md}");
    }

    #[test]
    fn notes_join_but_not_a_turn_scoped_one() {
        let mut pending = vec![];
        let mut prompt = Prompt::user("Hi.");
        prompt
            .seat_with((Role::Assistant, "Hello."), &mut pending)
            .unwrap();
        let scoped =
            SystemMessage::from("Be brief.").clear_at(ClearAt::NextUserMessage);
        for note in [
            SystemMessage::add_tool(query()),
            SystemMessage::remove_tool("get_weather"),
            scoped,
        ] {
            prompt.seat_with(note, &mut pending).unwrap();
        }
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].content.len(), 2);
    }

    /// Defined, then called, on the wire.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_tool_changes_live() {
        let client = crate::Client::new(crate::utils::load_api_key().await)
            .unwrap()
            .beta(crate::Beta::InlineTools);
        let mut prompt =
            Prompt::user("How many rows are in `orders`? Use a tool.")
                .model(crate::Id::Haiku55)
                .add_tool(CustomMethodDef::simple("get_time", "Get the time."));
        let change = SystemMessage::add_tool(query()).without_tool("get_time");
        prompt.push_message(change).unwrap();
        let reply = client.message(&prompt).await.unwrap();
        assert_eq!(reply.tool_use().unwrap().name, "db_query");
    }
}
