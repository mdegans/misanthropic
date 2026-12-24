//! The [MCP connector]: remote MCP servers the *API* connects to, and calls,
//! itself. An [`McpServer`] says where a server is, an [`McpToolset`] which of
//! its tools the model gets.
//!
//! [MCP connector]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector>

use std::{borrow::Cow, collections::BTreeMap};

use serde::{Deserialize, Serialize};

use super::{MethodDef, ServerMethodDef};
use crate::{key::Token, prompt::message::CacheControl};

#[cfg(any(
    all(feature = "client", feature = "log"),
    feature = "markdown",
    test
))]
const REDACTED: &str = "[REDACTED]";

/// A remote MCP server for the API to connect to (the [MCP connector]), added
/// with [`Prompt::add_mcp_server`]. The API requires exactly one
/// [`McpToolset`] per server, and one of the [`Beta::McpClient20261121`] flags.
///
/// ```no_run
/// use misanthropic::{Prompt, tool::{McpServer, McpToolset}};
///
/// # fn main() -> Result<(), std::env::VarError> {
/// // To send with `client.beta(Beta::McpClient20261121)`.
/// let prompt = Prompt::user("Is there a page on turn order?")
///     .add_mcp_server(
///         McpServer::new("docs", "https://mcp.example.com/mcp")
///             .authorization_token(std::env::var("DOCS_TOKEN")?),
///     )
///     .add_tool(McpToolset::new("docs").deny(["delete_page"]));
/// # Ok(())
/// # }
/// ```
///
/// The API runs the calls: each [`Block::McpToolUse`] is answered by a
/// [`Block::McpToolResult`] in the same assistant turn, or the turn stops with
/// [`StopReason::PauseTurn`]; resend it with the same servers to go on.
///
/// - Only HTTP servers reachable from the internet, and only their *tools*.
/// - A server that can't be reached fails the whole request with a 400.
/// - Not eligible for [zero data retention].
/// - [`Client::count_tokens`] refuses a prompt with MCP servers.
///
/// # Security
///
/// What a server returns goes to the model before your code sees it: connect
/// only servers you trust.
///
/// The [`authorization_token`](Self::authorization_token) is redacted in
/// [`Debug`], in the client's logs and in a rendered [`Prompt`] (Markdown and
/// HTML), along with everything in the [`url`](Self::url) after the host,
/// where some servers want a secret too. But it is a field of the request body, and serde can't tell a request from
/// a file, so **a serialized [`Prompt`] holds the token in the clear**. Call
/// [`Prompt::forget_mcp_tokens`] on a prompt you save, and set the token again
/// once it is loaded (it has likely expired by then anyway).
///
/// [MCP connector]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector>
/// [zero data retention]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector#data-retention>
/// [`Prompt`]: crate::Prompt
/// [`Prompt::add_mcp_server`]: crate::Prompt::add_mcp_server
/// [`Prompt::forget_mcp_tokens`]: crate::Prompt::forget_mcp_tokens
/// [`Beta::McpClient20261121`]: crate::Beta::McpClient20261121
/// [`Block::McpToolUse`]: crate::prompt::message::Block::McpToolUse
/// [`Block::McpToolResult`]: crate::prompt::message::Block::McpToolResult
/// [`StopReason::PauseTurn`]: crate::response::StopReason::PauseTurn
/// [`Client::count_tokens`]: crate::client
/// [`Debug`]: std::fmt::Debug
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename = "url")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "McpServer",
        transform = crate::json_schema::Tag("url")
    )
)]
#[non_exhaustive]
pub struct McpServer {
    /// The server's URL, `https` only.
    pub url: Cow<'static, str>,
    /// Your name for the server, unique in the request, by which an
    /// [`McpToolset`] refers to it. Keep to ASCII letters, digits, `-` and
    /// `_`: Claude Opus 5.6 and Sonnet 5.6 refuse some others, such as a
    /// colon.
    pub name: Cow<'static, str>,
    /// OAuth access token, for a server that needs one. Getting and
    /// refreshing it is [up to you].
    ///
    /// [up to you]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector#authentication>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization_token: Option<Token>,
}

impl McpServer {
    /// The server at `url`, to be called `name`.
    pub fn new(
        name: impl Into<Cow<'static, str>>,
        url: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            url: url.into(),
            name: name.into(),
            authorization_token: None,
        }
    }

    /// Set the OAuth access [`Token`] the API sends the server.
    pub fn authorization_token(mut self, token: impl Into<Token>) -> Self {
        self.authorization_token = Some(token.into());
        self
    }
}

impl std::fmt::Debug for McpServer {
    /// Hides the token, and the URL past its host.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("McpServer")
            .field("url", &redact_url(&self.url))
            .field("name", &self.name)
            .field("authorization_token", &self.authorization_token)
            .finish()
    }
}

/// `url` with only its scheme, host and port left: servers take secrets in the
/// user info, the query and even the path.
fn redact_url(url: &str) -> String {
    match url::Url::parse(url) {
        // An opaque origin (that of no web URL) would read `null`.
        Ok(url) if url.origin().is_tuple() => {
            format!("{}/[REDACTED]", url.origin().ascii_serialization())
        }
        _ => "[REDACTED]".into(),
    }
}

/// Redact each [`McpServer`] in a request `body`, wherever its `mcp_servers`
/// is (a batch nests them), as [`McpServer`]'s `Debug` does. For logging and
/// rendering.
#[cfg(any(
    all(feature = "client", feature = "log"),
    feature = "markdown",
    test
))]
pub(crate) fn redact(body: &mut serde_json::Value) {
    use serde_json::Value;

    match body {
        Value::Object(map) => {
            for (key, value) in map {
                match value {
                    Value::Array(servers) if key == "mcp_servers" => servers
                        .iter_mut()
                        .filter_map(Value::as_object_mut)
                        .for_each(|server| {
                            if let Some(url) = server.get_mut("url") {
                                *url = redact_url(
                                    url.as_str().unwrap_or_default(),
                                )
                                .into();
                            }
                            if let Some(token) =
                                server.get_mut("authorization_token")
                            {
                                *token = REDACTED.into();
                            }
                        }),
                    value => redact(value),
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(redact),
        _ => {}
    }
}

/// Which tools of an [`McpServer`] the model gets, and how. Added with
/// [`Prompt::add_tool`]; every tool is enabled unless told otherwise.
///
/// ```
/// use misanthropic::{Prompt, tool::{McpServer, McpToolset}};
///
/// let prompt = Prompt::default()
///     .add_mcp_server(McpServer::new("wiki", "https://mcp.example.com/mcp"))
///     // Only these two...
///     .add_tool(McpToolset::new("wiki").allow(["search", "read_page"]));
/// // ...or all but this one:
/// let toolset = McpToolset::new("wiki").deny(["delete_page"]);
/// ```
///
/// - **[Tool search]**: [`defer_loading`](Self::defer_loading) keeps the
///   tools out of the context until a [`ToolSearch`] finds them, as a
///   [`ToolReference`] to `{server}_{tool}`. [`Prompt::defer_tools`] leaves
///   toolsets alone.
/// - **[Prompt caching]**: tools come first in the cache prefix, so a server
///   that changes its list invalidates the cache (and can fail the [prefix
///   check] on thinking blocks). [`pin`](Self::pin) the list to prevent it.
/// - **[Programmatic tool calling]** can't call MCP tools: there is no
///   `allowed_callers`.
/// - The API accepts names the server doesn't list, so a misspelled name in
///   [`deny`](Self::deny) denies nothing. [`allow`](Self::allow) fails safe.
///
/// [Tool search]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool#mcp-integration>
/// [Prompt caching]: <https://platform.claude.com/docs/en/build-with-claude/prompt-caching>
/// [prefix check]: <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks>
/// [Programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
/// [`Prompt::add_tool`]: crate::Prompt::add_tool
/// [`Prompt::defer_tools`]: crate::Prompt::defer_tools
/// [`ToolSearch`]: crate::tool::ToolSearch
/// [`ToolReference`]: crate::prompt::message::ToolReference
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpToolset {
    /// The [`McpServer::name`] these tools are from.
    pub mcp_server_name: Cow<'static, str>,
    /// Configuration for every tool [`configs`](Self::configs) doesn't
    /// override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_config: Option<McpToolConfig>,
    /// Overrides by tool name, each field on its own: what one leaves unset
    /// comes from [`default_config`](Self::default_config).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configs: Option<BTreeMap<Cow<'static, str>, McpToolConfig>>,
    /// The server's tool list, pinned. See [`pin`](Self::pin).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<McpTool>>,
    /// Set a cache breakpoint after this toolset. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

impl McpToolset {
    /// All the tools of the [`McpServer`] with this
    /// [`name`](McpServer::name).
    pub fn new(mcp_server_name: impl Into<Cow<'static, str>>) -> Self {
        Self {
            mcp_server_name: mcp_server_name.into(),
            default_config: None,
            configs: None,
            tools: None,
            cache_control: None,
        }
    }

    /// Enable only these tools (and any allowed before): the default becomes
    /// disabled, so an empty list leaves no tool at all.
    pub fn allow<N>(mut self, tools: impl IntoIterator<Item = N>) -> Self
    where
        N: Into<Cow<'static, str>>,
    {
        self.default_config.get_or_insert_default().enabled = Some(false);
        self.enable(tools, true)
    }

    /// Disable these tools. The others stay as they are.
    pub fn deny<N>(self, tools: impl IntoIterator<Item = N>) -> Self
    where
        N: Into<Cow<'static, str>>,
    {
        self.enable(tools, false)
    }

    fn enable<N>(
        mut self,
        tools: impl IntoIterator<Item = N>,
        enabled: bool,
    ) -> Self
    where
        N: Into<Cow<'static, str>>,
    {
        for tool in tools {
            self.configs
                .get_or_insert_default()
                .entry(tool.into())
                .or_default()
                .enabled = Some(enabled);
        }
        self
    }

    /// Set whether tools load only when a [tool search] finds them, unless
    /// [configured](Self::configure) otherwise.
    ///
    /// [tool search]: crate::tool::ToolSearch
    pub fn defer_loading(mut self, defer_loading: bool) -> Self {
        self.default_config.get_or_insert_default().defer_loading =
            Some(defer_loading);
        self
    }

    /// Set one tool's whole [`McpToolConfig`], replacing any it had.
    ///
    /// ```
    /// # use misanthropic::tool::{McpToolConfig, McpToolset};
    /// // Defer every tool but the one that is always wanted.
    /// let toolset = McpToolset::new("wiki")
    ///     .defer_loading(true)
    ///     .configure("search", McpToolConfig::default().defer_loading(false));
    /// ```
    pub fn configure(
        mut self,
        tool: impl Into<Cow<'static, str>>,
        config: McpToolConfig,
    ) -> Self {
        self.configs
            .get_or_insert_default()
            .insert(tool.into(), config);
        self
    }

    /// [Pin the tool list]: the API doesn't ask the server for its tools, and
    /// the toolset has exactly these, as configured. Take them from the
    /// [`McpToolListing`] of an earlier response, given by
    /// [`Content::mcp_tool_listings`].
    ///
    /// A conversation that sends its listing back needs no pin. Needs
    /// [`Beta::McpClient20260915`] or later.
    ///
    /// [Pin the tool list]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector#pin-mcp-tool-list>
    /// [`Content::mcp_tool_listings`]: crate::prompt::message::Content::mcp_tool_listings
    /// [`Beta::McpClient20260915`]: crate::Beta::McpClient20260915
    pub fn pin(mut self, tools: impl IntoIterator<Item = McpTool>) -> Self {
        self.tools = Some(tools.into_iter().collect());
        self
    }

    /// Set a 5-minute cache breakpoint after this toolset. See
    /// [`Prompt::cache`](crate::Prompt::cache).
    pub fn cache(self) -> Self {
        self.cache_with(CacheControl::ephemeral())
    }

    /// Set a 1-hour cache breakpoint after this toolset.
    pub fn cache_1h(self) -> Self {
        self.cache_with(CacheControl::one_hour())
    }

    /// Set a cache breakpoint after this toolset with a caller-provided
    /// [`CacheControl`].
    pub fn cache_with(mut self, cache_control: CacheControl) -> Self {
        self.cache_control = Some(cache_control);
        self
    }
}

impl From<McpToolset> for MethodDef {
    fn from(toolset: McpToolset) -> Self {
        MethodDef::Server(ServerMethodDef::McpToolset(toolset))
    }
}

/// How the model gets a tool of an [`McpToolset`]. What is unset is inherited:
/// from [`McpToolset::default_config`], then the API's defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpToolConfig {
    /// Whether the model gets the tool; the API's default is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Whether the tool loads only when a [tool search] finds it; the API's
    /// default is `false`.
    ///
    /// [tool search]: crate::tool::ToolSearch
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
}

impl McpToolConfig {
    /// Set whether the model gets the tool.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = Some(enabled);
        self
    }

    /// Set whether the tool loads only when a [tool search] finds it.
    ///
    /// [tool search]: crate::tool::ToolSearch
    pub fn defer_loading(mut self, defer_loading: bool) -> Self {
        self.defer_loading = Some(defer_loading);
        self
    }
}

/// A tool as an MCP server lists it: in an [`McpToolListing`], or
/// [pinned](McpToolset::pin).
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpTool {
    /// The tool's name, without the server's.
    pub name: Cow<'static, str>,
    /// What the tool does, if the server says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Cow<'static, str>>,
    /// JSON schema of the tool's input, verbatim.
    pub input_schema: serde_json::Value,
    /// Whatever else the listing says of the tool. Kept, because a listing
    /// goes back as it came.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

impl McpTool {
    /// A tool with no [`description`](Self::description).
    pub fn new(
        name: impl Into<Cow<'static, str>>,
        input_schema: serde_json::Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: None,
            input_schema,
            other: Default::default(),
        }
    }

    /// Set the description.
    pub fn description(
        mut self,
        description: impl Into<Cow<'static, str>>,
    ) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// The tools the API got from an [`McpServer`] while it made a response
/// ([`Block::McpToolListing`]).
///
/// Leave it in the assistant turn you send back, and the API uses it instead
/// of asking the server again; the server must still be in
/// [`Prompt::mcp_servers`](crate::Prompt#structfield.mcp_servers). To use it
/// in another conversation, [`pin`](McpToolset::pin) its
/// [`tools`](Self::tools).
///
/// [`Block::McpToolListing`]: crate::prompt::message::Block::McpToolListing
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpToolListing {
    /// The [`McpServer::name`] the tools are from.
    pub mcp_server_name: Cow<'static, str>,
    /// All the server's tools, disabled ones included.
    pub tools: Vec<McpTool>,
}

impl McpToolListing {
    /// The `tools` of the server called `mcp_server_name`.
    pub fn new(
        mcp_server_name: impl Into<Cow<'static, str>>,
        tools: impl IntoIterator<Item = McpTool>,
    ) -> Self {
        Self {
            mcp_server_name: mcp_server_name.into(),
            tools: tools.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Prompt, prompt::message::Block, utils::roundtrip};

    const TOKEN: &str = "not-a-real-token";

    fn server() -> McpServer {
        McpServer::new(
            "wiki",
            "https://user:hunter2@mcp.example.com:8443/s/s3cret/mcp?key=k3y",
        )
        .authorization_token(TOKEN.to_string())
    }

    fn assert_no_secrets(text: &str) {
        for secret in [TOKEN, "hunter2", "s3cret", "k3y"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        assert!(text.contains("https://mcp.example.com:8443/"), "{text}");
    }

    #[test]
    fn debug_hides_secrets() {
        let prompt = Prompt::user("Hi.").add_mcp_server(server());
        for debug in [
            format!("{:?}", server()),
            format!("{prompt:?}"),
            format!("{prompt:#?}"),
            format!("{:?}", crate::CachedPrompt::from(prompt.clone())),
        ] {
            assert_no_secrets(&debug);
        }
        #[cfg(feature = "markdown")]
        {
            use crate::markdown::{Options, ToMarkdown};

            // The mode to log, or hand to another model: settings and all.
            let options = Options::transcript();
            let text = prompt.markdown_custom(options).unwrap();
            assert_no_secrets(&text);
            #[cfg(feature = "html")]
            {
                use crate::html::ToHtml;

                let html = prompt.html_custom(options);
                assert_no_secrets(&html);
            }
        }
        // Nothing to go by: hide it all.
        let bad = McpServer::new("bad", "s3cret");
        assert!(!format!("{bad:?}").contains("s3cret"));
        let odd = format!("{:?}", McpServer::new("odd", "x-mcp://h/s3cret"));
        assert!(!odd.contains("s3cret") && !odd.contains("null"), "{odd}");
    }

    /// Alone, in a batch, and next to a key that only looks like it.
    #[test]
    fn logged_bodies_hide_secrets() {
        let prompt = Prompt::user("mcp_servers").add_mcp_server(server());
        let body = serde_json::to_value(&prompt).unwrap();
        assert!(body.to_string().contains(TOKEN), "sent in the clear");

        let mut batch = serde_json::Value::Object(
            [(
                "requests".to_string(),
                vec![body.clone(), body.clone()].into(),
            )]
            .into_iter()
            .collect(),
        );
        redact(&mut batch);
        assert_no_secrets(&batch.to_string());

        let mut plain = serde_json::to_value(Prompt::user("Hi.")).unwrap();
        let before = plain.clone();
        redact(&mut plain);
        assert_eq!(plain, before);
    }

    #[test]
    fn a_saved_prompt_keeps_or_forgets_its_token() {
        let mut prompt = Prompt::user("Hi.").add_mcp_server(server());
        let json = serde_json::to_string(&prompt).unwrap();
        let back: Prompt = serde_json::from_str(&json).unwrap();
        assert_eq!(back, prompt);
        prompt.forget_mcp_tokens();
        let json = serde_json::to_string(&prompt).unwrap();
        assert!(!json.contains(TOKEN));
        assert!(!json.contains("authorization_token"));
    }

    /// The docs' shapes, and those the API accepted (2026-12-23).
    #[test]
    fn wire_shape() {
        let server = McpServer::new("wiki", "https://mcp.example.com/mcp");
        let wire = r#"{"type":"url","url":"https://mcp.example.com/mcp","name":"wiki"}"#;
        assert_eq!(serde_json::to_string(&server).unwrap(), wire);
        assert_eq!(roundtrip::<McpServer>(wire), server);

        let set = || McpToolset::new("wiki");
        for (built, wire) in [
            (set(), r#"{"type":"mcp_toolset","mcp_server_name":"wiki"}"#),
            (
                set().allow(["a", "b"]),
                r#"{"type":"mcp_toolset","mcp_server_name":"wiki","default_config":{"enabled":false},"configs":{"a":{"enabled":true},"b":{"enabled":true}}}"#,
            ),
            (
                set().allow([""; 0]),
                r#"{"type":"mcp_toolset","mcp_server_name":"wiki","default_config":{"enabled":false}}"#,
            ),
            (
                set().deny(["a"]).cache(),
                r#"{"type":"mcp_toolset","mcp_server_name":"wiki","configs":{"a":{"enabled":false}},"cache_control":{"type":"ephemeral"}}"#,
            ),
            (
                // The docs' mixed example: `allow` keeps a tool's other
                // settings.
                set()
                    .defer_loading(true)
                    .configure(
                        "a",
                        McpToolConfig::default().defer_loading(false),
                    )
                    .allow(["a", "b"]),
                r#"{"type":"mcp_toolset","mcp_server_name":"wiki","default_config":{"enabled":false,"defer_loading":true},"configs":{"a":{"enabled":true,"defer_loading":false},"b":{"enabled":true}}}"#,
            ),
            (
                set().pin([McpTool::new(
                    "a",
                    serde_json::from_str(r#"{"type":"object"}"#).unwrap(),
                )
                .description("Does a.")]),
                r#"{"type":"mcp_toolset","mcp_server_name":"wiki","tools":[{"name":"a","description":"Does a.","input_schema":{"type":"object"}}]}"#,
            ),
        ] {
            let built = MethodDef::from(built);
            assert_eq!(serde_json::to_string(&built).unwrap(), wire);
            assert_eq!(roundtrip::<MethodDef>(wire), built);
            assert_eq!(built.name(), "wiki");
        }
    }

    /// Nothing the API adds to a listing is lost on the way back to it.
    #[test]
    fn a_listing_keeps_what_it_does_not_know() {
        let block: Block = roundtrip(
            r#"{"type":"mcp_tool_listing","mcp_server_name":"wiki","tools":[{
                "name":"a","title":"A","description":"Does a.",
                "input_schema":{"type":"object"},
                "annotations":{"readOnlyHint":true}}]}"#,
        );
        let Block::McpToolListing { listing } = block else {
            panic!("{block:?}");
        };
        assert_eq!(listing.tools[0].other["title"], "A");
        roundtrip::<McpToolset>(&format!(
            r#"{{"mcp_server_name":"wiki","tools":{}}}"#,
            serde_json::to_string(&listing.tools).unwrap()
        ));
    }

    #[test]
    fn a_captured_listing_pins() {
        let block: Block = serde_json::from_str(include_str!(
            "../../test/data/server_tools/mcp_tool_listing.json"
        ))
        .unwrap();
        let content = crate::prompt::message::Content(vec![block]);
        let listing = content.mcp_tool_listings().next().unwrap();
        assert_eq!(listing.mcp_server_name, "deepwiki");
        let toolset = McpToolset::new(listing.mcp_server_name.clone())
            .pin(listing.tools.clone());
        assert_eq!(toolset.tools.unwrap()[0].name, "ask_wiki_question");
    }
}
