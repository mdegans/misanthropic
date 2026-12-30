//! [`Tool`] [`Use`] and friends.
use std::{borrow::Cow, hash::Hash};

use serde::{Deserialize, Serialize};

#[allow(unused_imports)]
use crate::Prompt;
use crate::prompt::message::Content;

mod toolbox;
pub use toolbox::ToolBox;

mod mcp;
pub(crate) use mcp::redact_url;
pub use mcp::{McpServer, McpTool, McpToolConfig, McpToolListing, McpToolset};

mod mailbox;
pub use mailbox::{
    Mailbox, MailboxClosed, Notification, Notifications, TryRecvError,
};

mod typed;
pub use typed::{ErasedMethod, Method, Methods, ToolArgs, Typed};

mod wait;
pub use wait::{Wait, WaitInput, WaitVersion};

/// Shared `impl Tool` body for [`Typed`] and `#[tool]`-generated tools. Not a
/// stable API; named by generated code only.
#[doc(hidden)]
pub use typed::{dispatch_methods, methods_definitions};

/// `#[derive(ToolArgs)]` — the front door for **hand-written** [`Method`]
/// impls: it generates the [`NAME`](ToolArgs::NAME)/[`DESCRIPTION`](ToolArgs::DESCRIPTION)
/// consts (from the struct ident + doc comment, overridable with
/// `#[tool(name = "…", description = "…")]`) so you don't write them by hand.
/// Most tools instead want the all-in-one [`macro@tool`] attribute, which
/// derives this for you. Co-located with the [`ToolArgs`] trait (same path,
/// different namespaces) so one `use misanthropic::tool::ToolArgs;` brings in
/// both, as with `serde`'s `Serialize`.
#[cfg(feature = "derive")]
pub use misanthropic_derive::ToolArgs;

/// `#[tool]` — the all-in-one path: an attribute on an `impl` block that
/// generates the [`Method`] / [`ToolArgs`] / [`Methods`] wiring from
/// `#[method]`-tagged async fns, and an `impl` [`Tool`]: add the type to a
/// [`ToolBox`] as it is, with no [`Typed`] around it. For finer control,
/// hand-write [`Method`] impls and reach for [`macro@ToolArgs`] instead.
#[cfg(feature = "derive")]
pub use misanthropic_derive::tool;

#[cfg(feature = "notepad")]
mod notepad;
#[cfg(feature = "notepad")]
pub use notepad::Notepad;

/// Client-side execution of the [`memory`](ServerMethodDef::Memory) tool: the typed
/// [`Command`](memory::Command) vocabulary and the [`FsMemoryBackend`]
/// reference implementation.
///
/// [`FsMemoryBackend`]: memory::FsMemoryBackend
#[cfg(feature = "memory")]
pub mod memory;

/// Client-side execution of the [`text_editor`](ServerMethodDef::TextEditor)
/// tool: the typed [`Command`](text_editor::Command) vocabulary and the
/// [`FsEditorBackend`] reference implementation.
///
/// [`FsEditorBackend`]: text_editor::FsEditorBackend
#[cfg(feature = "text-editor")]
pub mod text_editor;

/// Client-side execution of the [`bash`](ServerMethodDef::Bash) tool: the typed
/// [`Command`](bash::Command) vocabulary, the `bashd` daemon wire protocol,
/// the [`BashSandbox`](bash::BashSandbox) trait, and the [`BashTool`](bash::BashTool)
/// adapter. Bring your own sandbox, or enable `bash-container` for `DockerSandbox`.
#[cfg(feature = "bash")]
pub mod bash;

mod advisor;
pub use advisor::{Advisor, AdvisorVersion};

#[cfg(feature = "computer")]
pub mod computer;
#[cfg(feature = "computer")]
pub use computer::{Computer, ComputerToolset};

#[cfg(feature = "browser")]
pub mod browser;
#[cfg(feature = "browser")]
pub use browser::BrowserToolset;

#[cfg(any(feature = "computer", feature = "browser"))]
mod toolset;
#[cfg(any(feature = "computer", feature = "browser"))]
pub use toolset::{CommandError, MemberConfig, ScrollDirection};

/// Pure path/text helpers shared by the file-oriented client-executed tools'
/// filesystem backends (`memory::FsMemoryBackend`, `text_editor::FsEditorBackend`).
#[cfg(any(feature = "memory-fs", feature = "text-editor-fs"))]
mod fs;

/// The lines where a `str_replace`'s text was found more than once, for the
/// model: the first hundred, and how many more. A short text can be on every
/// line of a long file.
#[cfg(any(feature = "memory-fs", feature = "text-editor-fs"))]
fn list_lines(lines: &[usize]) -> String {
    const MOST: usize = 100;

    let shown = lines
        .iter()
        .take(MOST)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    match lines.len().saturating_sub(MOST) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// Constrain the [`Assistant`]'s choice of [`CustomMethodDef`]s.
///
/// # Note:
/// - Anthropic calls this a "tool" in the API, but since [`Tool`]s can have
///   multiple [`CustomMethodDef`] in this crate, we use "method" instead.
///
/// [`Assistant`]: crate::prompt::message::Role::Assistant
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ToolChoice"))]
#[non_exhaustive]
pub enum Choice {
    /// [`Model`] chooses whether and which [`CustomMethodDef`] of a [`Tool`] to use.
    ///
    /// [`Model`]: crate::model::ModelInfo
    Auto {
        /// If `true`, the model uses at most one tool (no parallel calls).
        #[serde(default, skip_serializing_if = "is_false")]
        disable_parallel_tool_use: bool,
    },
    /// Model must use at least one of the provided [`CustomMethodDef`]s.
    Any {
        /// If `true`, the model uses at most one tool (no parallel calls).
        #[serde(default, skip_serializing_if = "is_false")]
        disable_parallel_tool_use: bool,
    },
    /// Model must use a specific [`CustomMethodDef`].
    #[serde(rename = "tool")]
    Method {
        /// The [`MethodDef::name`] to use.
        name: String,
        /// If `true`, the model uses at most one tool (no parallel calls).
        #[serde(default, skip_serializing_if = "is_false")]
        disable_parallel_tool_use: bool,
    },
    /// The model must not use any tool, even if tools are provided.
    None,
}

/// Serde helper: skip a `bool` field when it is `false`.
fn is_false(b: &bool) -> bool {
    !*b
}

impl Default for Choice {
    /// [`Choice::Auto`] with parallel tool use enabled.
    fn default() -> Self {
        Self::Auto {
            disable_parallel_tool_use: false,
        }
    }
}

impl Choice {
    /// [`Model`] chooses whether and which tool to use (the default).
    ///
    /// [`Model`]: crate::model::ModelInfo
    pub fn auto() -> Self {
        Self::default()
    }

    /// Model must use at least one of the provided tools.
    pub fn any() -> Self {
        Self::Any {
            disable_parallel_tool_use: false,
        }
    }

    /// Model must use the [`CustomMethodDef`] with this name.
    pub fn method(name: impl Into<String>) -> Self {
        Self::Method {
            name: name.into(),
            disable_parallel_tool_use: false,
        }
    }

    /// Model must not use any tool.
    pub fn none() -> Self {
        Self::None
    }

    /// Constrain the model to at most one tool call (no parallel use). A no-op
    /// for [`Choice::None`].
    pub fn disable_parallel_tool_use(mut self) -> Self {
        match &mut self {
            Self::Auto {
                disable_parallel_tool_use,
            }
            | Self::Any {
                disable_parallel_tool_use,
            }
            | Self::Method {
                disable_parallel_tool_use,
                ..
            } => *disable_parallel_tool_use = true,
            Self::None => {}
        }
        self
    }
}

/// A **predefined** tool, identified on the wire by a versioned `type` rather
/// than a schema you supply — as opposed to a custom [`CustomMethodDef`]. Add one
/// with [`Prompt::add_tool`] (it takes anything [`Into<MethodDef>`], so these
/// drop in next to custom tools).
///
/// Most are **server-executed**: the API runs them internally and returns a
/// [`Block::ServerToolUse`] plus the tool's result block *in the response* —
/// you never handle execution and never return a [`tool::Result`]. Long-running
/// ones may pause the turn; see [`StopReason::PauseTurn`]. The exceptions are
/// [`Wait`] and the memory, text editor and bash tools (behind the features of
/// those names), which are **client-executed**: the API defines them but the
/// model emits an ordinary [`Use`] you run yourself, exactly like a custom tool.
///
/// The wire `type` is **versioned** (e.g. `web_search_20250305`). A tool's
/// config carries its version (e.g. [`WebSearchVersion`]); the two tool
/// searches have one each.
///
/// [`Prompt::add_tool`]: crate::Prompt::add_tool
/// [`Into<MethodDef>`]: MethodDef
/// [`Block::ServerToolUse`]: crate::prompt::message::Block::ServerToolUse
/// [`tool::Result`]: Result
/// [`StopReason::PauseTurn`]: crate::response::StopReason::PauseTurn
#[derive(Clone, Debug, Serialize, Deserialize, derive_more::From)]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ServerMethodDef {
    /// The [tool-search tool], regex variant (`tool_search_tool_regex_20251119`).
    /// The model writes Python-`re`-style patterns to discover tools marked
    /// [`defer_loading`](CustomMethodDef::defer_loading); the matching definitions are
    /// expanded into the conversation on demand. See [`tool_search_regex`].
    ///
    /// [tool-search tool]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/tool-search-tool>
    /// [`tool_search_regex`]: ServerMethodDef::tool_search_regex
    #[serde(rename = "tool_search_tool_regex_20251119")]
    ToolSearchRegex(ToolSearch<ToolSearchRegexName>),
    /// [`ToolSearchRegex`](Self::ToolSearchRegex) by its undated `type`,
    /// `tool_search_tool_regex`, which the API takes for the latest version.
    /// A definition that came so stays so, as another `type` would lose its
    /// prompt cache.
    #[from(skip)]
    #[serde(rename = "tool_search_tool_regex")]
    ToolSearchRegexLatest(ToolSearch<ToolSearchRegexName>),
    /// The [tool-search tool], BM25 variant (`tool_search_tool_bm25_20251119`).
    /// Like [`ToolSearchRegex`](Self::ToolSearchRegex) but the model searches
    /// with natural-language queries instead of regex. See
    /// [`tool_search_bm25`].
    ///
    /// [tool-search tool]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/tool-search-tool>
    /// [`tool_search_bm25`]: ServerMethodDef::tool_search_bm25
    #[serde(rename = "tool_search_tool_bm25_20251119")]
    ToolSearchBm25(ToolSearch<ToolSearchBm25Name>),
    /// [`ToolSearchBm25`](Self::ToolSearchBm25) by its undated `type`,
    /// `tool_search_tool_bm25`: see
    /// [`ToolSearchRegexLatest`](Self::ToolSearchRegexLatest).
    #[from(skip)]
    #[serde(rename = "tool_search_tool_bm25")]
    ToolSearchBm25Latest(ToolSearch<ToolSearchBm25Name>),
    /// The tools of an [`McpServer`] (`mcp_toolset`): many tools, which the
    /// API runs through its [MCP connector]. A call is a
    /// [`Block::McpToolUse`].
    ///
    /// [MCP connector]: <https://platform.claude.com/docs/en/agents-and-tools/mcp-connector>
    /// [`Block::McpToolUse`]: crate::prompt::message::Block::McpToolUse
    #[serde(rename = "mcp_toolset")]
    McpToolset(McpToolset),
    // The configs below carry their own versioned `type`. Serde wants untagged
    // variants last.
    /// Anthropic's [web search tool] (`web_search_*`, see
    /// [`WebSearchVersion`]). The model issues queries and receives results it
    /// can cite via [`Citation::WebSearchResultLocation`].
    ///
    /// [web search tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool>
    /// [`Citation::WebSearchResultLocation`]: crate::prompt::Citation::WebSearchResultLocation
    #[serde(untagged)]
    WebSearch(WebSearch),
    /// Anthropic's [web fetch tool] (`web_fetch_*`, see [`WebFetchVersion`]).
    /// The model retrieves the text (or, for PDFs, the base64 bytes) of a URL
    /// that already appeared in the conversation, as a
    /// [`Block::WebFetchToolResult`].
    ///
    /// [web fetch tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-fetch-tool>
    /// [`Block::WebFetchToolResult`]: crate::prompt::message::Block::WebFetchToolResult
    #[serde(untagged)]
    WebFetch(WebFetch),
    /// Anthropic's [code execution] tool (`code_execution_*`, see
    /// [`CodeExecutionVersion`]). The model runs code in a sandboxed container;
    /// the output arrives as a [`Block::CodeExecutionToolResult`] or one of its
    /// bash and text editor siblings. Enabling it also unlocks [programmatic
    /// tool calling]: a [`CustomMethodDef`] whose
    /// [`allowed_callers`](CustomMethodDef::allowed_callers) include
    /// [`code_execution_20260120`] may be invoked from that code, pausing the
    /// turn with a `tool_use` you fulfill normally.
    ///
    /// [code execution]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool>
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    /// [`Block::CodeExecutionToolResult`]: crate::prompt::message::Block::CodeExecutionToolResult
    /// [`code_execution_20260120`]: AllowedCaller::code_execution_20260120
    #[serde(untagged)]
    CodeExecution(CodeExecution),
    /// Anthropic's [wait tool] (`wait_*`, see [`WaitVersion`]): how the model
    /// waits for the result of a call answered with [`Result::running`]. You
    /// answer its calls: see [`Wait`].
    ///
    /// [wait tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/make-tool-calls-async#declare-the-wait-tool>
    /// [`Result::running`]: Result::running
    #[serde(untagged)]
    Wait(Wait),
    /// The [advisor tool] (`advisor_*`): the model consults a more capable
    /// one mid-turn, and the advice arrives as a
    /// [`Block::AdvisorToolResult`]. See [`Advisor`].
    ///
    /// [advisor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/advisor-tool>
    /// [`Block::AdvisorToolResult`]: crate::prompt::message::Block::AdvisorToolResult
    #[serde(untagged)]
    Advisor(Advisor),
    /// The [computer use] toolset (`computer_toolset_*`), *client-side* like
    /// [`Memory`]: one entry declares 17 tools, and *you* run every call. See
    /// [`ComputerToolset`].
    ///
    /// [computer use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool>
    #[cfg(feature = "computer")]
    #[serde(untagged)]
    ComputerToolset(ComputerToolset),
    /// The beta [computer use] tool that [`ComputerToolset`] succeeds
    /// (`computer_*`). See [`Computer`].
    ///
    /// [computer use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool#earlier-tool-versions>
    #[cfg(feature = "computer")]
    #[serde(untagged)]
    Computer(Computer),
    /// The [browser use] toolset (`browser_toolset_*`), *client-side* like
    /// [`Memory`]: one entry declares up to 31 tools, and *you* run every
    /// call. See [`BrowserToolset`].
    ///
    /// [browser use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool>
    #[cfg(feature = "browser")]
    #[serde(untagged)]
    BrowserToolset(BrowserToolset),
    /// Anthropic's [memory tool] (`memory_*`, see [`MemoryVersion`]) — a
    /// *client-side* predefined tool. The API defines it but does **not** run
    /// it: the model emits an ordinary [`Use`] (`name: "memory"`) whose input
    /// is a [`memory::Command`], and *you* execute it (e.g. with
    /// [`memory::FsMemoryBackend`]) and answer with a [`tool::Result`] — just
    /// like a custom tool. So it *defines* like a server tool and *executes*
    /// like a custom one. See [`Memory`].
    ///
    /// [memory tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/memory-tool>
    /// [`memory::Command`]: crate::tool::memory::Command
    /// [`memory::FsMemoryBackend`]: crate::tool::memory::FsMemoryBackend
    /// [`tool::Result`]: Result
    #[cfg(feature = "memory")]
    #[serde(untagged)]
    Memory(Memory),
    /// Anthropic's [text editor tool] (`text_editor_*`, see
    /// [`TextEditorVersion`]) — a *client-side* predefined tool, like
    /// [`Memory`]. The API defines it but does **not** run it: the model emits
    /// an ordinary [`Use`] (`name: "str_replace_based_edit_tool"`) whose input
    /// is a [`text_editor::Command`], and *you* execute it (e.g. with
    /// [`text_editor::FsEditorBackend`]) and answer with a [`tool::Result`].
    /// See [`TextEditor`].
    ///
    /// [text editor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/text-editor-tool>
    /// [`text_editor::Command`]: crate::tool::text_editor::Command
    /// [`text_editor::FsEditorBackend`]: crate::tool::text_editor::FsEditorBackend
    /// [`tool::Result`]: Result
    #[cfg(feature = "text-editor")]
    #[serde(untagged)]
    TextEditor(TextEditor),
    /// Anthropic's [bash tool] (`bash_*`, see [`BashVersion`]) — a
    /// *client-side* predefined tool, like [`Memory`]. The API defines it but
    /// does **not** run it: the model emits an ordinary [`Use`] (`name:
    /// "bash"`) whose input is a [`bash::Command`], and *you* execute it in a
    /// sandbox (e.g. with the `bash-container` `DockerSandbox`) and answer with
    /// a [`tool::Result`]. See [`Bash`].
    ///
    /// [bash tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/bash-tool>
    /// [`bash::Command`]: crate::tool::bash::Command
    /// [`tool::Result`]: Result
    #[cfg(feature = "bash")]
    #[serde(untagged)]
    Bash(Bash),
}

impl ServerMethodDef {
    /// The [`WebSearch`] server tool, e.g.
    /// `ServerMethodDef::web_search(WebSearch::latest().max_uses(5))`.
    pub fn web_search(config: WebSearch) -> Self {
        Self::WebSearch(config)
    }

    /// The [`WebFetch`] server tool, e.g.
    /// `ServerMethodDef::web_fetch(WebFetch::latest().max_uses(5))`.
    pub fn web_fetch(config: WebFetch) -> Self {
        Self::WebFetch(config)
    }

    /// The regex [tool-search tool](Self::ToolSearchRegex). Add it alongside a
    /// catalog of [`defer_loading`](CustomMethodDef::defer_loading) tools (see
    /// [`Prompt::defer_tools`]) so the model can find them on demand without
    /// paying for every schema up front.
    ///
    /// [`Prompt::defer_tools`]: crate::Prompt::defer_tools
    pub fn tool_search_regex() -> Self {
        Self::ToolSearchRegex(ToolSearch::regex())
    }

    /// The BM25 [tool-search tool](Self::ToolSearchBm25), the
    /// natural-language counterpart to [`tool_search_regex`](Self::tool_search_regex).
    pub fn tool_search_bm25() -> Self {
        Self::ToolSearchBm25(ToolSearch::bm25())
    }

    /// The [code execution](Self::CodeExecution) tool with default
    /// configuration; see [`CodeExecution::latest`] for the newest version.
    /// Required for [programmatic tool calling].
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    pub fn code_execution() -> Self {
        Self::CodeExecution(CodeExecution::default())
    }

    /// The [`Wait`] tool, e.g.
    /// `ServerMethodDef::wait(Wait::default().max_wait_seconds(600))`. A
    /// *client-side* tool: you answer its calls yourself.
    pub fn wait(config: Wait) -> Self {
        Self::Wait(config)
    }

    /// The [memory](Self::Memory) tool with default configuration. A
    /// *client-side* tool: you execute its [`Command`](memory::Command)s
    /// yourself (the API does not run it). See [`Memory`].
    #[cfg(feature = "memory")]
    pub fn memory() -> Self {
        Self::Memory(Memory::default())
    }

    /// The [text editor](Self::TextEditor) tool with default configuration. A
    /// *client-side* tool: you execute its [`Command`](text_editor::Command)s
    /// yourself (the API does not run it). See [`TextEditor`].
    #[cfg(feature = "text-editor")]
    pub fn text_editor() -> Self {
        Self::TextEditor(TextEditor::default())
    }

    /// The [bash](Self::Bash) tool with default configuration. A *client-side*
    /// tool: you execute its [`Command`](bash::Command)s in a sandbox yourself
    /// (the API does not run it). See [`Bash`].
    #[cfg(feature = "bash")]
    pub fn bash() -> Self {
        Self::Bash(Bash::default())
    }

    /// Whether this server tool carries a cache breakpoint.
    pub fn is_cached(&self) -> bool {
        self.cache_control().is_some()
    }

    /// Whether you answer its calls, with a [`tool::Result`](Result): the
    /// memory, text editor and bash tools, [`Wait`], and computer and browser
    /// use. The API runs the others.
    pub fn is_client_side(&self) -> bool {
        // Exhaustive on purpose: a new tool must be classified.
        match self {
            Self::WebSearch(_)
            | Self::WebFetch(_)
            | Self::ToolSearchRegex(_)
            | Self::ToolSearchRegexLatest(_)
            | Self::ToolSearchBm25(_)
            | Self::ToolSearchBm25Latest(_)
            | Self::CodeExecution(_)
            | Self::Advisor(_)
            | Self::McpToolset(_) => false,
            Self::Wait(_) => true,
            #[cfg(feature = "memory")]
            Self::Memory(_) => true,
            #[cfg(feature = "text-editor")]
            Self::TextEditor(_) => true,
            #[cfg(feature = "bash")]
            Self::Bash(_) => true,
            #[cfg(feature = "computer")]
            Self::ComputerToolset(_) | Self::Computer(_) => true,
            #[cfg(feature = "browser")]
            Self::BrowserToolset(_) => true,
        }
    }

    /// The bare wire `name` the model emits for this tool (e.g. `"memory"`,
    /// `"web_search"`) — *not* the versioned `type` tag. Used by
    /// [`ToolBox`] to route client-executed predefined
    /// tools (like `memory`) by their fixed, un-namespaced name.
    ///
    /// A client toolset's is its calls' [`toolset_name`](Use::toolset_name):
    /// their [`name`](Use::name) is a member's, like `"left_click"`. An
    /// [`McpToolset`](Self::McpToolset) has no name of its own; this is its
    /// server's.
    pub fn name(&self) -> &str {
        match self {
            Self::McpToolset(c) => &c.mcp_server_name,
            Self::WebSearch(_) => "web_search",
            Self::WebFetch(_) => "web_fetch",
            Self::ToolSearchRegex(_) | Self::ToolSearchRegexLatest(_) => {
                "tool_search_tool_regex"
            }
            Self::ToolSearchBm25(_) | Self::ToolSearchBm25Latest(_) => {
                "tool_search_tool_bm25"
            }
            Self::CodeExecution(_) => "code_execution",
            Self::Wait(_) => Wait::NAME,
            #[cfg(feature = "memory")]
            Self::Memory(_) => "memory",
            #[cfg(feature = "text-editor")]
            Self::TextEditor(_) => "str_replace_based_edit_tool",
            #[cfg(feature = "bash")]
            Self::Bash(_) => "bash",
            Self::Advisor(_) => "advisor",
            #[cfg(feature = "computer")]
            Self::ComputerToolset(_) | Self::Computer(_) => computer::TOOLSET,
            #[cfg(feature = "browser")]
            Self::BrowserToolset(_) => browser::TOOLSET,
        }
    }

    /// This tool's cache breakpoint, if any.
    fn cache_control(&self) -> Option<&crate::prompt::message::CacheControl> {
        match self {
            Self::WebSearch(c) => c.cache_control.as_ref(),
            Self::WebFetch(c) => c.cache_control.as_ref(),
            Self::ToolSearchRegex(c) | Self::ToolSearchRegexLatest(c) => {
                c.cache_control.as_ref()
            }
            Self::ToolSearchBm25(c) | Self::ToolSearchBm25Latest(c) => {
                c.cache_control.as_ref()
            }
            Self::CodeExecution(c) => c.cache_control.as_ref(),
            Self::Wait(c) => c.cache_control.as_ref(),
            Self::McpToolset(c) => c.cache_control.as_ref(),
            #[cfg(feature = "memory")]
            Self::Memory(c) => c.cache_control.as_ref(),
            #[cfg(feature = "text-editor")]
            Self::TextEditor(c) => c.cache_control.as_ref(),
            #[cfg(feature = "bash")]
            Self::Bash(c) => c.cache_control.as_ref(),
            Self::Advisor(c) => c.cache_control.as_ref(),
            #[cfg(feature = "computer")]
            Self::ComputerToolset(c) => c.cache_control.as_ref(),
            #[cfg(feature = "computer")]
            Self::Computer(c) => c.cache_control.as_ref(),
            #[cfg(feature = "browser")]
            Self::BrowserToolset(c) => c.cache_control.as_ref(),
        }
    }

    /// Set this tool's cache breakpoint.
    fn set_cache_control(
        &mut self,
        cache_control: crate::prompt::message::CacheControl,
    ) {
        match self {
            Self::WebSearch(c) => c.cache_control = Some(cache_control),
            Self::WebFetch(c) => c.cache_control = Some(cache_control),
            Self::ToolSearchRegex(c) | Self::ToolSearchRegexLatest(c) => {
                c.cache_control = Some(cache_control)
            }
            Self::ToolSearchBm25(c) | Self::ToolSearchBm25Latest(c) => {
                c.cache_control = Some(cache_control)
            }
            Self::CodeExecution(c) => c.cache_control = Some(cache_control),
            Self::Wait(c) => c.cache_control = Some(cache_control),
            Self::McpToolset(c) => c.cache_control = Some(cache_control),
            #[cfg(feature = "memory")]
            Self::Memory(c) => c.cache_control = Some(cache_control),
            #[cfg(feature = "text-editor")]
            Self::TextEditor(c) => c.cache_control = Some(cache_control),
            #[cfg(feature = "bash")]
            Self::Bash(c) => c.cache_control = Some(cache_control),
            Self::Advisor(c) => c.cache_control = Some(cache_control),
            #[cfg(feature = "computer")]
            Self::ComputerToolset(c) => c.cache_control = Some(cache_control),
            #[cfg(feature = "computer")]
            Self::Computer(c) => c.cache_control = Some(cache_control),
            #[cfg(feature = "browser")]
            Self::BrowserToolset(c) => c.cache_control = Some(cache_control),
        }
    }
}

/// The setters every predefined tool config shares.
macro_rules! server_tool_setters {
    ($config:ident $(<$n:ident>)?) => {
        cache_setters!($config $(<$n>)?);

        impl $(<$n>)? $config $(<$n>)? {
            /// Set which contexts may call this tool: the model
            /// ([`AllowedCaller::direct`]) or code it runs
            /// ([`AllowedCaller::code_execution_20260120`]). An empty iterator
            /// clears it back to the API's default.
            pub fn allowed_callers(
                mut self,
                callers: impl IntoIterator<Item = AllowedCaller>,
            ) -> Self {
                let callers: Vec<_> = callers.into_iter().collect();
                self.allowed_callers =
                    (!callers.is_empty()).then_some(callers);
                self
            }

            /// Set whether this tool loads only when a [tool
            /// search](ToolSearch) finds it. Then a cache breakpoint can't be
            /// on it.
            pub fn defer_loading(mut self, defer_loading: bool) -> Self {
                self.defer_loading = Some(defer_loading);
                self
            }
        }
    };
}

/// The cache breakpoint setters of a predefined tool's config.
macro_rules! cache_setters {
    ($config:ident $(<$n:ident>)?) => {
        impl $(<$n>)? $config $(<$n>)? {
            /// Set a 5-minute cache breakpoint on this tool. See
            /// [`Prompt::cache`](crate::Prompt::cache).
            pub fn cache(self) -> Self {
                self.cache_with(
                    crate::prompt::message::CacheControl::ephemeral(),
                )
            }

            /// Set a 1-hour cache breakpoint on this tool.
            pub fn cache_1h(self) -> Self {
                self.cache_with(
                    crate::prompt::message::CacheControl::one_hour(),
                )
            }

            /// Set a cache breakpoint on this tool with a caller-provided
            /// [`CacheControl`](crate::prompt::message::CacheControl).
            pub fn cache_with(
                mut self,
                cache_control: crate::prompt::message::CacheControl,
            ) -> Self {
                self.cache_control = Some(cache_control);
                self
            }
        }
    };
}

server_tool_setters!(WebSearch);
server_tool_setters!(WebFetch);
server_tool_setters!(CodeExecution);
server_tool_setters!(ToolSearch<N>);
cache_setters!(Wait);
#[cfg(feature = "memory")]
server_tool_setters!(Memory);
#[cfg(feature = "text-editor")]
server_tool_setters!(TextEditor);
#[cfg(feature = "bash")]
server_tool_setters!(Bash);

/// Bridge the predefined tool configs straight into a [`MethodDef`], so
/// [`Prompt::add_tool`] accepts them (`Into` is not transitive).
macro_rules! server_tool_method_defs {
    ($($config:ty),+ $(,)?) => {$(
        impl From<$config> for MethodDef {
            fn from(config: $config) -> Self {
                MethodDef::Server(config.into())
            }
        }
    )+};
}

server_tool_method_defs!(
    WebSearch,
    WebFetch,
    CodeExecution,
    Wait,
    ToolSearch<ToolSearchRegexName>,
    ToolSearch<ToolSearchBm25Name>,
);
#[cfg(feature = "memory")]
server_tool_method_defs!(Memory);
#[cfg(feature = "text-editor")]
server_tool_method_defs!(TextEditor);
#[cfg(feature = "bash")]
server_tool_method_defs!(Bash);

/// Configuration for the [tool-search] server tools
/// ([`ServerMethodDef::ToolSearchRegex`] / [`ServerMethodDef::ToolSearchBm25`]).
/// Construct via [`ToolSearch::regex`] or [`ToolSearch::bm25`]; the marker type
/// `N` fixes the wire `name`.
///
/// [tool-search]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "ToolSearch_for_{N}",
        bound = "N: schemars::JsonSchema + Default + Serialize"
    )
)]
#[non_exhaustive]
pub struct ToolSearch<N> {
    /// The fixed tool `name`, supplied automatically by [`Default`]. Not meant
    /// to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: N,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
}

impl ToolSearch<ToolSearchRegexName> {
    /// The [regex](ServerMethodDef::ToolSearchRegex) tool search.
    pub fn regex() -> Self {
        Self::default()
    }
}

impl ToolSearch<ToolSearchBm25Name> {
    /// The [BM25](ServerMethodDef::ToolSearchBm25) tool search.
    pub fn bm25() -> Self {
        Self::default()
    }
}

/// What the versions of a predefined tool share: each is its wire `type`, a
/// string that starts with `$prefix`. Serialized by the enum's derive.
macro_rules! tool_version {
    ($version:ident, $prefix:literal, { $($known:ident = $name:literal),+ $(,)? }) => {
        impl $version {
            /// Every known version (all variants but
            /// [`Other`](Self::Other)), oldest first.
            pub const KNOWN: &'static [Self] = &[$(Self::$known),+];

            /// The version as it is on the wire.
            pub fn name(&self) -> &str {
                match self {
                    $(Self::$known => $name,)+
                    Self::Other(name) => name,
                }
            }
        }

        impl std::fmt::Display for $version {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str(self.name())
            }
        }

        /// A string names a known version, or a
        /// [`Other`](Self::Other) one.
        impl<T> From<T> for $version
        where
            T: Into<Cow<'static, str>>,
        {
            fn from(name: T) -> Self {
                let name = name.into();
                Self::KNOWN
                    .iter()
                    .find(|known| known.name() == name)
                    .cloned()
                    .unwrap_or(Self::Other(name))
            }
        }

        impl PartialEq for $version {
            fn eq(&self, other: &Self) -> bool {
                self.name() == other.name()
            }
        }

        impl Eq for $version {}

        impl PartialOrd for $version {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }

        // The names end in a date, so they sort by age.
        impl Ord for $version {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                self.name().cmp(other.name())
            }
        }

        impl std::hash::Hash for $version {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                self.name().hash(state)
            }
        }

        // Only this tool's own `type`s: the configs are untagged variants, so
        // a version that took any string would claim other tools.
        impl<'de> Deserialize<'de> for $version {
            fn deserialize<D>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let name = String::deserialize(deserializer)?;
                if name.starts_with($prefix) {
                    Ok(name.into())
                } else {
                    Err(serde::de::Error::invalid_value(
                        serde::de::Unexpected::Str(&name),
                        &concat!("a type starting with `", $prefix, "`"),
                    ))
                }
            }
        }
    };
}

tool_version!(WebSearchVersion, "web_search_", {
    V20250305 = "web_search_20250305",
    V20260209 = "web_search_20260209",
    V20260318 = "web_search_20260318",
});
tool_version!(WebFetchVersion, "web_fetch_", {
    V20250910 = "web_fetch_20250910",
    V20260209 = "web_fetch_20260209",
    V20260309 = "web_fetch_20260309",
    V20260318 = "web_fetch_20260318",
});
tool_version!(CodeExecutionVersion, "code_execution_", {
    V20250825 = "code_execution_20250825",
    V20260120 = "code_execution_20260120",
    V20260521 = "code_execution_20260521",
});
tool_version!(WaitVersion, "wait_", {
    V20261101 = "wait_20261101",
});
#[cfg(feature = "memory")]
tool_version!(MemoryVersion, "memory_", {
    V20250818 = "memory_20250818",
});
#[cfg(feature = "text-editor")]
tool_version!(TextEditorVersion, "text_editor_", {
    V20250728 = "text_editor_20250728",
});
#[cfg(feature = "bash")]
tool_version!(BashVersion, "bash_", {
    V20250124 = "bash_20250124",
});

/// A version of the [web search tool], sent as [`WebSearch`]'s `type`. Later
/// versions compare greater, and a string converts to one.
///
/// [web search tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool>
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum WebSearchVersion {
    /// `web_search_20250305`: every result enters the context. The only version
    /// on some [other platforms].
    ///
    /// [other platforms]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool#feature-availability>
    #[default]
    #[serde(rename = "web_search_20250305")]
    V20250305,
    /// `web_search_20260209`: adds [dynamic filtering].
    ///
    /// [dynamic filtering]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool#dynamic-filtering>
    #[serde(rename = "web_search_20260209")]
    V20260209,
    /// `web_search_20260318`: adds
    /// [`response_inclusion`](WebSearch::response_inclusion).
    #[serde(rename = "web_search_20260318")]
    V20260318,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Configuration for the [web search tool] ([`ServerMethodDef::WebSearch`]).
///
/// [`Default`] is the basic [version](WebSearchVersion), which every model and
/// platform takes. [`WebSearch::latest`] has [dynamic filtering]: the model
/// searches from code and only what the code prints enters the context.
///
/// ```
/// use misanthropic::{Prompt, tool::{UserLocation, WebSearch}};
///
/// let prompt = Prompt::default().add_tool(
///     WebSearch::latest()
///         .max_uses(5)
///         .allowed_domains(["anthropic.com", "docs.rs"])
///         .user_location(UserLocation::default().country("PT")),
/// );
/// ```
///
/// [web search tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool>
/// [dynamic filtering]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool#dynamic-filtering>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WebSearch {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: WebSearchVersion,
    /// The fixed tool `name` (`"web_search"`), supplied automatically by
    /// [`Default`]. Not meant to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: WebSearchName,
    /// Maximum number of searches the model may run per turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    /// Only return results from these domains. See
    /// [`Self::allowed_domains`](fn@Self::allowed_domains).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_domains: Option<Vec<Cow<'static, str>>>,
    /// Never return results from these domains. See
    /// [`Self::blocked_domains`](fn@Self::blocked_domains).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_domains: Option<Vec<Cow<'static, str>>>,
    /// Approximate user location used to bias results.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_location: Option<UserLocation>,
    /// Whether the response keeps results that code consumed. See
    /// [`Self::response_inclusion`](fn@Self::response_inclusion).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_inclusion: Option<ResponseInclusion>,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, enables [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
}

impl WebSearch {
    /// The newest [version](WebSearchVersion) this crate supports
    /// (`web_search_20260318`); a later release may point it at a newer one.
    ///
    /// Its searches run from code by default, so a model without [programmatic
    /// tool calling] (Claude Haiku 4.5) refuses it, and it is not eligible for
    /// [zero data retention]. For either, set
    /// [`allowed_callers`](Self::allowed_callers) to
    /// [`AllowedCaller::direct`].
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    /// [zero data retention]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/server-tools#zdr-and-allowed-callers>
    pub fn latest() -> Self {
        Self::default().version(WebSearchVersion::V20260318)
    }

    /// Set the tool's [version](WebSearchVersion).
    pub fn version(mut self, version: impl Into<WebSearchVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Set the maximum number of [searches per turn].
    ///
    /// [searches per turn]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool#max-uses>
    pub fn max_uses(mut self, max_uses: u32) -> Self {
        self.max_uses = Some(max_uses);
        self
    }

    /// Only return results from these domains. Entries are bare hosts, no
    /// scheme, and cover their subdomains; a path is allowed
    /// (`example.com/blog`). An empty list is sent as is, and the API refuses
    /// it. Mutually exclusive with [`blocked_domains`](Self::blocked_domains).
    pub fn allowed_domains<D>(
        mut self,
        domains: impl IntoIterator<Item = D>,
    ) -> Self
    where
        D: Into<Cow<'static, str>>,
    {
        self.allowed_domains =
            Some(domains.into_iter().map(Into::into).collect());
        self
    }

    /// Never return results from these domains, written as for
    /// [`allowed_domains`](Self::allowed_domains) and mutually exclusive with
    /// it.
    pub fn blocked_domains<D>(
        mut self,
        domains: impl IntoIterator<Item = D>,
    ) -> Self
    where
        D: Into<Cow<'static, str>>,
    {
        self.blocked_domains =
            Some(domains.into_iter().map(Into::into).collect());
        self
    }

    /// Set the approximate user location used to bias results.
    pub fn user_location(mut self, location: UserLocation) -> Self {
        self.user_location = Some(location);
        self
    }

    /// Set whether the response keeps the search results that completed code
    /// consumed. Needs [`WebSearchVersion::V20260318`]; the API refuses it on
    /// an earlier one.
    pub fn response_inclusion(mut self, inclusion: ResponseInclusion) -> Self {
        self.response_inclusion = Some(inclusion);
        self
    }

    /// Set [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = Some(strict);
        self
    }
}

/// Whether a response keeps the [`WebSearch`] or [`WebFetch`] calls made, and
/// consumed, by completed [code execution]. Direct calls are always kept, and
/// tokens are billed the same either way.
///
/// [code execution]: ServerMethodDef::CodeExecution
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ResponseInclusion {
    /// Keep the call and its result (the API's default).
    #[default]
    Full,
    /// Drop both, for callers who only need what the code printed.
    Excluded,
}

/// A version of the [web fetch tool], sent as [`WebFetch`]'s `type`. Later
/// versions compare greater, and a string converts to one.
///
/// [web fetch tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-fetch-tool>
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum WebFetchVersion {
    /// `web_fetch_20250910`: the whole page enters the context. The only
    /// version on some other platforms.
    #[default]
    #[serde(rename = "web_fetch_20250910")]
    V20250910,
    /// `web_fetch_20260209`: adds [dynamic filtering].
    ///
    /// [dynamic filtering]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-fetch-tool#dynamic-filtering>
    #[serde(rename = "web_fetch_20260209")]
    V20260209,
    /// `web_fetch_20260309`: adds [`use_cache`](WebFetch::use_cache).
    #[serde(rename = "web_fetch_20260309")]
    V20260309,
    /// `web_fetch_20260318`: adds
    /// [`response_inclusion`](WebFetch::response_inclusion).
    #[serde(rename = "web_fetch_20260318")]
    V20260318,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Configuration for the [web fetch tool] ([`ServerMethodDef::WebFetch`]).
///
/// [`Default`] is the basic [version](WebFetchVersion), which every model and
/// platform takes. [`WebFetch::latest`] has [dynamic filtering]: the model
/// fetches from code and only what the code prints enters the context. Unlike
/// [`WebSearch`], [`citations`](Self::citations) are off by default.
///
/// The model may only fetch a URL that already appeared in the conversation
/// (a user message, a client tool result, or a prior search/fetch result; see
/// [`UrlSources`]); it cannot fetch URLs it invents.
///
/// ```
/// use misanthropic::{Prompt, tool::WebFetch};
///
/// let prompt = Prompt::default().add_tool(
///     WebFetch::latest()
///         .max_uses(5)
///         .max_content_tokens(50_000)
///         .use_cache(false),
/// );
/// ```
///
/// [web fetch tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-fetch-tool>
/// [dynamic filtering]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-fetch-tool#dynamic-filtering>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WebFetch {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: WebFetchVersion,
    /// The fixed tool `name` (`"web_fetch"`), supplied automatically by
    /// [`Default`]. Not meant to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: WebFetchName,
    /// Maximum number of fetches the model may run per turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    /// Only fetch from these domains. See
    /// [`Self::allowed_domains`](fn@Self::allowed_domains).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_domains: Option<Vec<Cow<'static, str>>>,
    /// Never fetch from these domains. See
    /// [`Self::blocked_domains`](fn@Self::blocked_domains).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_domains: Option<Vec<Cow<'static, str>>>,
    /// Enable citations on the fetched document, so the model cites passages on
    /// its response [`Text`](crate::prompt::message::Block::Text) blocks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub citations: Option<crate::prompt::message::CitationsConfig>,
    /// Truncate fetched text to roughly this many tokens, to cap the cost of
    /// large pages. It doesn't apply to PDFs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_content_tokens: Option<u32>,
    /// Which parts of the conversation the model may take URLs from. Unset,
    /// every source is allowed. A URL found only in excluded sources fails
    /// with a `url_not_in_prior_context` error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url_sources: Option<UrlSources>,
    /// Whether a cached copy of a page will do. See
    /// [`Self::use_cache`](fn@Self::use_cache).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_cache: Option<bool>,
    /// Whether the response keeps pages that code consumed. See
    /// [`Self::response_inclusion`](fn@Self::response_inclusion).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_inclusion: Option<ResponseInclusion>,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, enables [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
}

impl WebFetch {
    /// The newest [version](WebFetchVersion) this crate supports
    /// (`web_fetch_20260318`); a later release may point it at a newer one.
    ///
    /// Like [`WebSearch::latest`], its fetches run from code by default: see
    /// there for the models and retention terms that need
    /// [`AllowedCaller::direct`].
    pub fn latest() -> Self {
        Self::default().version(WebFetchVersion::V20260318)
    }

    /// Set the tool's [version](WebFetchVersion).
    pub fn version(mut self, version: impl Into<WebFetchVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Set the maximum number of [fetches per turn].
    ///
    /// [fetches per turn]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-fetch-tool#max-uses>
    pub fn max_uses(mut self, max_uses: u32) -> Self {
        self.max_uses = Some(max_uses);
        self
    }

    /// Only fetch from these domains. Entries are bare hosts, no scheme, and
    /// cover their subdomains. An empty list is sent as is, and the API refuses
    /// it. Mutually exclusive with [`blocked_domains`](Self::blocked_domains).
    pub fn allowed_domains<D>(
        mut self,
        domains: impl IntoIterator<Item = D>,
    ) -> Self
    where
        D: Into<Cow<'static, str>>,
    {
        self.allowed_domains =
            Some(domains.into_iter().map(Into::into).collect());
        self
    }

    /// Never fetch from these domains, written as for
    /// [`allowed_domains`](Self::allowed_domains) and mutually exclusive with
    /// it.
    pub fn blocked_domains<D>(
        mut self,
        domains: impl IntoIterator<Item = D>,
    ) -> Self
    where
        D: Into<Cow<'static, str>>,
    {
        self.blocked_domains =
            Some(domains.into_iter().map(Into::into).collect());
        self
    }

    /// Set whether the model may cite the fetched document.
    pub fn citations(mut self, enabled: bool) -> Self {
        self.citations =
            Some(crate::prompt::message::CitationsConfig { enabled });
        self
    }

    /// Truncate fetched text to roughly this many tokens.
    pub fn max_content_tokens(mut self, max_content_tokens: u32) -> Self {
        self.max_content_tokens = Some(max_content_tokens);
        self
    }

    /// Set which parts of the conversation the model may take URLs from.
    pub fn url_sources(mut self, url_sources: UrlSources) -> Self {
        self.url_sources = Some(url_sources);
        self
    }

    /// Set whether a cached copy of a page will do; `false` fetches it afresh,
    /// and slower. Needs [`WebFetchVersion::V20260309`] or later; the API
    /// refuses it on an earlier one.
    pub fn use_cache(mut self, use_cache: bool) -> Self {
        self.use_cache = Some(use_cache);
        self
    }

    /// Set whether the response keeps the pages that completed code consumed.
    /// Needs [`WebFetchVersion::V20260318`]; the API refuses it on an earlier
    /// one.
    pub fn response_inclusion(mut self, inclusion: ResponseInclusion) -> Self {
        self.response_inclusion = Some(inclusion);
        self
    }

    /// Set [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = Some(strict);
        self
    }
}

/// The [`url_sources`](WebFetch::url_sources) of a [`WebFetch`]: one optional
/// key per place a URL can come from. An unset key allows that source (the
/// API's default for each is `{"type": "all"}`).
///
/// ```
/// use misanthropic::tool::{ToolResultSource, UrlSources, WebFetch};
///
/// // Fetch URLs from anywhere but the `run_code` tool's results.
/// let fetch = WebFetch::default().url_sources(
///     UrlSources::default()
///         .client_tool_results(ToolResultSource::except(["run_code"])),
/// );
/// # let _ = fetch;
/// ```
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UrlSources {
    /// URLs in user messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_input: Option<UserInputSource>,
    /// URLs in the results of client-side tools. A filter names tools in the
    /// request's tools array; any other name fails the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_tool_results: Option<ToolResultSource<Cow<'static, str>>>,
    /// URLs in the results of earlier web searches and fetches. A filter
    /// names server tools in the request's tools array.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_tool_results: Option<ToolResultSource<ServerToolName>>,
}

impl UrlSources {
    /// Set whether user messages are a source.
    pub fn user_input(mut self, source: UserInputSource) -> Self {
        self.user_input = Some(source);
        self
    }

    /// Set which client tools' results are sources. See
    /// [`ToolResultSource::only`] and [`ToolResultSource::except`].
    pub fn client_tool_results(
        mut self,
        source: ToolResultSource<Cow<'static, str>>,
    ) -> Self {
        self.client_tool_results = Some(source);
        self
    }

    /// Set which server tools' results are sources, by [`ServerToolName`].
    pub fn server_tool_results(
        mut self,
        source: ToolResultSource<ServerToolName>,
    ) -> Self {
        self.server_tool_results = Some(source);
        self
    }
}

/// Whether a [`WebFetch`] may take URLs from user messages. Unlike a
/// [`ToolResultSource`], it can't be filtered.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum UserInputSource {
    /// URLs in any user message (the default).
    All,
    /// No URLs from user messages.
    None,
}

/// Which tools' results a [`WebFetch`] may take URLs from, in
/// [`UrlSources`]. `N` names a tool: a client tool's name, or a
/// [`ServerToolName`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ToolResultSource<N> {
    /// Every tool's results (the default).
    All,
    /// No tool's results.
    None,
    /// Only these tools' results. A tool added to the request later is not a
    /// source.
    Only {
        /// The tools whose results are sources.
        tools: Vec<SourceTool<N>>,
    },
    /// Every tool's results but these. A tool added to the request later is
    /// a source.
    Except {
        /// The tools whose results are not sources.
        tools: Vec<SourceTool<N>>,
    },
}

impl<N> ToolResultSource<N> {
    /// Only the results of `tools`. See [`Self::Only`].
    pub fn only<T>(tools: impl IntoIterator<Item = T>) -> Self
    where
        T: Into<N>,
    {
        Self::Only {
            tools: tools.into_iter().map(SourceTool::new).collect(),
        }
    }

    /// Every tool's results but those of `tools`. See [`Self::Except`].
    pub fn except<T>(tools: impl IntoIterator<Item = T>) -> Self
    where
        T: Into<N>,
    {
        Self::Except {
            tools: tools.into_iter().map(SourceTool::new).collect(),
        }
    }
}

/// A tool named in a [`ToolResultSource`] filter. Serializes as
/// `{"type": "tool_reference", "name": …}`: the same `type` as tool search's
/// [`ToolReference`], but keyed `name` rather than `tool_name`.
///
/// [`ToolReference`]: crate::prompt::message::ToolReference
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename = "tool_reference")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "SourceTool_for_{N}",
        transform = crate::json_schema::Tag("tool_reference")
    )
)]
#[non_exhaustive]
pub struct SourceTool<N> {
    /// The tool's name, as in the request's tools array.
    pub name: N,
}

impl<N> SourceTool<N> {
    /// Name a tool.
    pub fn new(name: impl Into<N>) -> Self {
        Self { name: name.into() }
    }
}

/// A server tool whose results can be a [`WebFetch`] URL source, named in
/// [`UrlSources::server_tool_results`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ServerToolName {
    /// [`ServerMethodDef::WebSearch`] (`"web_search"`).
    WebSearch,
    /// [`ServerMethodDef::WebFetch`] (`"web_fetch"`).
    WebFetch,
}

/// A version of the [code execution] tool, sent as [`CodeExecution`]'s `type`.
/// Later versions compare greater, and a string converts to one. Every model
/// that runs code takes them all.
///
/// [code execution]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool#tool-versions>
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum CodeExecutionVersion {
    /// `code_execution_20250825`: bash and file operations. It can't be used
    /// beside a [`WebSearch`] or [`WebFetch`] with dynamic filtering.
    #[serde(rename = "code_execution_20250825")]
    V20250825,
    /// `code_execution_20260120`: adds [programmatic tool calling] and an
    /// interpreter that keeps its state.
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    #[default]
    #[serde(rename = "code_execution_20260120")]
    V20260120,
    /// `code_execution_20260521`: the same runtime, but the model is told of
    /// the 90-second limit on each Python cell.
    #[serde(rename = "code_execution_20260521")]
    V20260521,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Configuration for the [code execution] server tool
/// ([`ServerMethodDef::CodeExecution`]). [`Default`] stays at
/// [`CodeExecutionVersion::V20260120`], so that an upgrade of this crate
/// doesn't change a cached prefix; [`CodeExecution::latest`] is the newest.
///
/// [code execution]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CodeExecution {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: CodeExecutionVersion,
    /// The fixed tool `name` (`"code_execution"`), supplied automatically by
    /// [`Default`]. Not meant to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: CodeExecutionName,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, enables [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
}

impl CodeExecution {
    /// The newest [version](CodeExecutionVersion) this crate supports
    /// (`code_execution_20260521`); a later release may point it at a newer
    /// one.
    pub fn latest() -> Self {
        Self::default().version(CodeExecutionVersion::V20260521)
    }

    /// Set the tool's [version](CodeExecutionVersion).
    pub fn version(mut self, version: impl Into<CodeExecutionVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Set [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = Some(strict);
        self
    }
}

/// A version of the [memory tool], sent as [`Memory`]'s `type`. Later versions
/// compare greater, and a string converts to one.
///
/// [memory tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/memory-tool>
#[cfg(feature = "memory")]
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum MemoryVersion {
    /// `memory_20250818`: the only version so far.
    #[default]
    #[serde(rename = "memory_20250818")]
    V20250818,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Configuration for Anthropic's [memory tool] ([`ServerMethodDef::Memory`]) — a
/// *client-side* predefined tool, with no schema of your own: the model emits
/// ordinary [`Use`] blocks (`name: "memory"`) carrying a [`memory::Command`]
/// that you execute and answer with a [`tool::Result`]. See
/// [`memory::FsMemoryBackend`] for a ready-made executor.
///
/// ```
/// use misanthropic::{Prompt, tool::Memory};
///
/// let prompt = Prompt::default().add_tool(Memory::latest().cache());
/// ```
///
/// [memory tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/memory-tool>
/// [`memory::Command`]: crate::tool::memory::Command
/// [`memory::FsMemoryBackend`]: crate::tool::memory::FsMemoryBackend
/// [`tool::Result`]: Result
#[cfg(feature = "memory")]
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Memory {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: MemoryVersion,
    /// The fixed tool `name` (`"memory"`), supplied automatically by
    /// [`Default`]. Not meant to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: MemoryName,
    /// Example calls. See [`Self::input_examples`](fn@Self::input_examples).
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<Vec<serde_json::Value>>")
    )]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_examples: Option<Vec<memory::Command>>,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, enables [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
}

#[cfg(feature = "memory")]
impl Memory {
    /// The newest [version](MemoryVersion) this crate supports
    /// (`memory_20250818`); a later release may point it at a newer one.
    pub fn latest() -> Self {
        Self::default().version(MemoryVersion::V20250818)
    }

    /// Set the tool's [version](MemoryVersion).
    pub fn version(mut self, version: impl Into<MemoryVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Set example calls to show the model (see [tool use examples]), in the
    /// place of any set before. The API does not check them against the
    /// tool's schema.
    ///
    /// [tool use examples]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools#providing-tool-use-examples>
    pub fn input_examples<C>(
        mut self,
        examples: impl IntoIterator<Item = C>,
    ) -> Self
    where
        C: Into<memory::Command>,
    {
        self.input_examples =
            Some(examples.into_iter().map(Into::into).collect());
        self
    }

    /// Set [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = Some(strict);
        self
    }
}

/// A version of the [text editor tool], sent as [`TextEditor`]'s `type`. Later
/// versions compare greater, and a string converts to one.
///
/// [text editor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/text-editor-tool>
#[cfg(feature = "text-editor")]
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum TextEditorVersion {
    /// `text_editor_20250728`: the version every current model takes.
    #[default]
    #[serde(rename = "text_editor_20250728")]
    V20250728,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows. The versions before
    /// `text_editor_20250728` were for models since retired, and those before
    /// `text_editor_20250429` had another tool name, which this crate does not
    /// send.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Configuration for Anthropic's [text editor tool]
/// ([`ServerMethodDef::TextEditor`]) — a *client-side* predefined tool, like
/// [`Memory`]: the model emits ordinary [`Use`] blocks (`name:
/// "str_replace_based_edit_tool"`) carrying a [`text_editor::Command`] that
/// you execute and answer with a [`tool::Result`]. See
/// [`text_editor::FsEditorBackend`] for a ready-made executor.
///
/// ```
/// use misanthropic::{Prompt, tool::TextEditor};
///
/// let prompt = Prompt::default()
///     .add_tool(TextEditor::latest().max_characters(10_000));
/// ```
///
/// [text editor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/text-editor-tool>
/// [`text_editor::Command`]: crate::tool::text_editor::Command
/// [`text_editor::FsEditorBackend`]: crate::tool::text_editor::FsEditorBackend
/// [`tool::Result`]: Result
#[cfg(feature = "text-editor")]
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TextEditor {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: TextEditorVersion,
    /// The fixed tool `name` (`"str_replace_based_edit_tool"`), supplied
    /// automatically by [`Default`]. Not meant to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: TextEditorName,
    /// Truncate what `view` shows. See
    /// [`Self::max_characters`](fn@Self::max_characters).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_characters: Option<u32>,
    /// Example calls. See [`Self::input_examples`](fn@Self::input_examples).
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<Vec<serde_json::Value>>")
    )]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_examples: Option<Vec<text_editor::Command>>,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, enables [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
}

#[cfg(feature = "text-editor")]
impl TextEditor {
    /// The newest [version](TextEditorVersion) this crate supports
    /// (`text_editor_20250728`); a later release may point it at a newer one.
    pub fn latest() -> Self {
        Self::default().version(TextEditorVersion::V20250728)
    }

    /// Set the tool's [version](TextEditorVersion).
    pub fn version(mut self, version: impl Into<TextEditorVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Tell the model that a `view` is truncated to roughly this many
    /// characters (at least 1), to cap the token cost of large files. The
    /// executor does the truncating.
    pub fn max_characters(mut self, max_characters: u32) -> Self {
        self.max_characters = Some(max_characters);
        self
    }

    /// Set example calls to show the model (see [tool use examples]), in the
    /// place of any set before. The API does not check them against the
    /// tool's schema.
    ///
    /// [tool use examples]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools#providing-tool-use-examples>
    pub fn input_examples<C>(
        mut self,
        examples: impl IntoIterator<Item = C>,
    ) -> Self
    where
        C: Into<text_editor::Command>,
    {
        self.input_examples =
            Some(examples.into_iter().map(Into::into).collect());
        self
    }

    /// Set [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = Some(strict);
        self
    }
}

/// A version of the [bash tool], sent as [`Bash`]'s `type`. Later versions
/// compare greater, and a string converts to one.
///
/// [bash tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/bash-tool>
#[cfg(feature = "bash")]
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum BashVersion {
    /// `bash_20250124`: the version every current model takes.
    #[default]
    #[serde(rename = "bash_20250124")]
    V20250124,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Configuration for Anthropic's [bash tool] ([`ServerMethodDef::Bash`]) — a
/// *client-side* predefined tool, like [`Memory`] and [`TextEditor`], whose
/// model-trained schema only elicits `command` and `restart`. Execute its
/// [`Command`](crate::tool::bash::Command)s with a
/// [`BashTool`](crate::tool::bash::BashTool) over some
/// [`BashSandbox`](crate::tool::bash::BashSandbox).
///
/// For the full run/restart/check_output/kill vocabulary (background jobs,
/// timeouts) plus completion callbacks, use the typed
/// [`RichBash`](crate::tool::bash::RichBash) tool instead.
///
/// ```
/// use misanthropic::{Prompt, tool::Bash};
///
/// let prompt = Prompt::default().add_tool(Bash::latest().strict(true));
/// ```
///
/// [bash tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/bash-tool>
#[cfg(feature = "bash")]
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Bash {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: BashVersion,
    /// The fixed tool `name` (`"bash"`), supplied automatically by
    /// [`Default`]. Not meant to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: BashName,
    /// Example calls. See [`Self::input_examples`](fn@Self::input_examples).
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<Vec<serde_json::Value>>")
    )]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_examples: Option<Vec<bash::Command>>,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, enables [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
}

#[cfg(feature = "bash")]
impl Bash {
    /// The newest [version](BashVersion) this crate supports
    /// (`bash_20250124`); a later release may point it at a newer one.
    pub fn latest() -> Self {
        Self::default().version(BashVersion::V20250124)
    }

    /// Set the tool's [version](BashVersion).
    pub fn version(mut self, version: impl Into<BashVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Set example calls to show the model (see [tool use examples]), in the
    /// place of any set before. The API does not check them against the
    /// tool's schema.
    ///
    /// [tool use examples]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools#providing-tool-use-examples>
    pub fn input_examples<C>(
        mut self,
        examples: impl IntoIterator<Item = C>,
    ) -> Self
    where
        C: Into<bash::Command>,
    {
        self.input_examples =
            Some(examples.into_iter().map(Into::into).collect());
        self
    }

    /// Set [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = Some(strict);
        self
    }
}

/// Define a zero-sized server-tool `name` marker that always (de)serializes as
/// one constant string, so the wire `name` can never be set to anything else.
/// Each is public-but-`#[doc(hidden)]`; none are part of the stable API.
macro_rules! tool_name_marker {
    ($(#[$meta:meta])* $name:ident => $wire:literal) => {
        $(#[$meta])*
        #[doc(hidden)]
        #[derive(Clone, Copy, Debug, Default)]
        #[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
        pub struct $name;

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                serializer.serialize_str($wire)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error> {
                let name = Cow::<str>::deserialize(deserializer)?;
                if name == $wire {
                    Ok($name)
                } else {
                    Err(serde::de::Error::custom(concat!(
                        "expected tool name \"",
                        $wire,
                        "\"",
                    )))
                }
            }
        }

        #[cfg(feature = "json-schema")]
        impl schemars::JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(
                _: &mut schemars::SchemaGenerator,
            ) -> schemars::Schema {
                crate::json_schema::const_str($wire)
            }
        }
    };
}

tool_name_marker!(
    /// The fixed `"web_search"` name for [`WebSearch`].
    WebSearchName => "web_search"
);
tool_name_marker!(
    /// The fixed `"web_fetch"` name for [`WebFetch`].
    WebFetchName => "web_fetch"
);
tool_name_marker!(
    /// The fixed `"tool_search_tool_regex"` name for
    /// [`ServerMethodDef::ToolSearchRegex`].
    ToolSearchRegexName => "tool_search_tool_regex"
);
tool_name_marker!(
    /// The fixed `"tool_search_tool_bm25"` name for
    /// [`ServerMethodDef::ToolSearchBm25`].
    ToolSearchBm25Name => "tool_search_tool_bm25"
);
tool_name_marker!(
    /// The fixed `"code_execution"` name for [`CodeExecution`].
    CodeExecutionName => "code_execution"
);
tool_name_marker!(
    /// The fixed `"wait"` name for [`Wait`].
    WaitName => "wait"
);
#[cfg(feature = "memory")]
tool_name_marker!(
    /// The fixed `"memory"` name for [`Memory`].
    MemoryName => "memory"
);
#[cfg(feature = "text-editor")]
tool_name_marker!(
    /// The fixed `"str_replace_based_edit_tool"` name for [`TextEditor`].
    TextEditorName => "str_replace_based_edit_tool"
);
#[cfg(feature = "bash")]
tool_name_marker!(
    /// The fixed `"bash"` name for [`Bash`].
    BashName => "bash"
);

// The advisor and the client toolsets, defined in their own modules. The
// macros are only in scope here, below their definitions.
server_tool_setters!(Advisor);
server_tool_method_defs!(Advisor);
tool_version!(AdvisorVersion, "advisor_", {
    V20260301 = "advisor_20260301",
});
tool_name_marker!(
    /// The fixed `"advisor"` name for [`Advisor`].
    AdvisorName => "advisor"
);
#[cfg(feature = "computer")]
mod computer_impls {
    use super::*;
    use computer::{ComputerToolsetVersion, ComputerVersion};

    server_tool_setters!(Computer);
    server_tool_method_defs!(Computer, ComputerToolset);
    tool_version!(ComputerToolsetVersion, "computer_toolset_", {
        V20260801 = "computer_toolset_20260801",
    });
    // Not `computer_`, which the toolset's versions start with too.
    tool_version!(ComputerVersion, "computer_2", {
        V20250124 = "computer_20250124",
        V20251124 = "computer_20251124",
    });
    tool_name_marker!(
        /// The fixed `"computer"` name for [`Computer`].
        ComputerName => "computer"
    );
}
#[cfg(feature = "computer")]
pub use computer_impls::ComputerName;
#[cfg(feature = "browser")]
mod browser_impls {
    use super::*;
    use browser::BrowserToolsetVersion;

    server_tool_method_defs!(BrowserToolset);
    tool_version!(BrowserToolsetVersion, "browser_toolset_", {
        V20260801 = "browser_toolset_20260801",
    });
}

/// Approximate user location used to bias [`WebSearch`] results. Serializes
/// with `type: "approximate"`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename = "approximate")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "UserLocation",
        transform = crate::json_schema::Tag("approximate")
    )
)]
#[non_exhaustive]
pub struct UserLocation {
    /// City name, e.g. `"San Francisco"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<Cow<'static, str>>,
    /// Region or state, e.g. `"California"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<Cow<'static, str>>,
    /// ISO 3166-1 alpha-2 country code, e.g. `"US"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<Cow<'static, str>>,
    /// IANA timezone, e.g. `"America/Los_Angeles"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<Cow<'static, str>>,
}

impl UserLocation {
    /// Set the city name.
    pub fn city(mut self, city: impl Into<Cow<'static, str>>) -> Self {
        self.city = Some(city.into());
        self
    }

    /// Set the region or state.
    pub fn region(mut self, region: impl Into<Cow<'static, str>>) -> Self {
        self.region = Some(region.into());
        self
    }

    /// Set the ISO 3166-1 alpha-2 country code.
    pub fn country(mut self, country: impl Into<Cow<'static, str>>) -> Self {
        self.country = Some(country.into());
        self
    }

    /// Set the IANA timezone.
    pub fn timezone(mut self, timezone: impl Into<Cow<'static, str>>) -> Self {
        self.timezone = Some(timezone.into());
        self
    }
}

/// An entry in a [`Prompt`]'s tools array: either a custom [`CustomMethodDef`] you
/// execute yourself via [`Tool::call`], or a [`ServerMethodDef`] the API runs
/// internally.
///
/// Distinguished on the wire by the presence of a `type` field — predefined
/// (server) tools carry a versioned one, custom tools do not. Most users never
/// name this type: [`Prompt::add_tool`] takes anything [`Into`] a `MethodDef`
/// (a [`CustomMethodDef`], a [`ServerMethodDef`], or — with the `memory` feature — a
/// `Memory`) and wraps the right variant.
///
/// [`Prompt::add_tool`]: crate::Prompt::add_tool
#[derive(
    Clone,
    Debug,
    Serialize,
    Deserialize,
    derive_more::From,
    derive_more::IsVariant,
)]
#[serde(untagged)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum MethodDef {
    /// A server-side tool the API executes (carries a `type`).
    Server(ServerMethodDef),
    /// A custom tool you execute via [`Tool::call`].
    Custom(CustomMethodDef),
}

impl MethodDef {
    /// The bare wire `name` this definition advertises — a custom tool's
    /// [`CustomMethodDef::name`] or a [`ServerMethodDef`]'s fixed name. This is the key a
    /// [`ToolBox`] routes on (namespaced for custom
    /// tools, left bare for server-declared ones).
    pub fn name(&self) -> &str {
        match self {
            Self::Custom(method) => &method.name,
            Self::Server(server) => server.name(),
        }
    }

    /// The custom [`CustomMethodDef`], if this is a [`MethodDef::Custom`].
    pub fn as_method(&self) -> Option<&CustomMethodDef> {
        match self {
            Self::Custom(method) => Some(method),
            Self::Server(_) => None,
        }
    }

    /// The custom [`CustomMethodDef`] mutably, if this is a [`MethodDef::Custom`].
    pub fn as_method_mut(&mut self) -> Option<&mut CustomMethodDef> {
        match self {
            Self::Custom(method) => Some(method),
            Self::Server(_) => None,
        }
    }

    /// This tool's cache breakpoint, if it carries one.
    pub fn cache_control(
        &self,
    ) -> Option<&crate::prompt::message::CacheControl> {
        match self {
            Self::Custom(method) => method.cache_control.as_ref(),
            Self::Server(server) => server.cache_control(),
        }
    }

    /// Returns true if this tool has a cache breakpoint set.
    pub fn is_cached(&self) -> bool {
        match self {
            Self::Custom(method) => method.is_cached(),
            Self::Server(server) => server.is_cached(),
        }
    }

    /// Set a cache breakpoint on this tool (custom or server), with a
    /// caller-provided [`CacheControl`](crate::prompt::message::CacheControl).
    pub fn cache_with(
        &mut self,
        cache_control: crate::prompt::message::CacheControl,
    ) -> &mut Self {
        match self {
            Self::Custom(method) => {
                method.cache_with(cache_control);
            }
            Self::Server(server) => server.set_cache_control(cache_control),
        }
        self
    }
}

/// A `Tool` that the [`Assistant`] can [`Use`]. Tools can have multiple
/// [`CustomMethodDef`]s. Tools should generally go in the [`ToolBox`].
///
/// [`Assistant`]: crate::prompt::message::Role::Assistant
#[async_trait::async_trait]
pub trait Tool: Send {
    /// [`Tool`] name.
    fn name(&self) -> &str;
    /// The [`MethodDef`]s this [`Tool`] contributes to a [`Prompt`]'s tools
    /// array. Usually [`Custom`](MethodDef::Custom) method schemas you execute,
    /// but a client-executed *predefined* tool (e.g. the
    /// `memory` tool's backend) instead contributes a
    /// [`Server`](MethodDef::Server) def — added by versioned name, routed by its
    /// fixed bare name rather than namespaced. See
    /// [`ToolBox`].
    fn definitions(&self) -> Vec<MethodDef>;
    /// [`Use`] the [`Tool`], returning a [`tool::Result`].
    ///
    /// [`tool::Result`]: Result
    async fn call(&mut self, call: Use) -> Result;
    /// Serialize tool state to json [`Value`]. [`Null`] if not possible.
    ///
    /// # Note:
    ///
    /// Takes &mut self to allow tools to update internal state during
    /// serialization if needed and because of lifetime issues with `&self`.
    ///
    /// For tools with external persistence (like databases), this should
    /// only serialize configuration/connection info, not the full state.
    ///
    /// [`Value`]: serde_json::Value
    /// [`Null`]: serde_json::Value::Null
    async fn save_json(&mut self) -> serde_json::Value {
        serde_json::Value::Null
    }
    /// Deserialize state from json [`Value`](serde_json::Value) if possible.
    ///
    /// For tools with external persistence, this should restore configuration
    /// and ensure the external state is accessible/initialized.
    // String is used for the message because a boxed error is not Send.
    async fn load_json(
        &mut self,
        _json: serde_json::Value,
    ) -> std::result::Result<(), String> {
        Ok(())
    }

    /// Hand this [`Tool`] its [`Mailbox`] — the outbox it pushes
    /// [`Notification`]s through. The [`ToolBox`] calls this on `add`, minting a
    /// mailbox stamped with the tool's (namespaced) name, *before*
    /// [`on_init`](Self::on_init). A *pusher* stores it (typically in a field, or
    /// via the `#[connect]` macro marker); a tool that never pushes keeps this
    /// default no-op and emits nothing.
    ///
    /// Sync and infallible on purpose: it only stashes a handle. Any spawning or
    /// I/O belongs in [`on_init`](Self::on_init), which runs later.
    fn connect(&mut self, _mailbox: Mailbox) {}

    /// Called when a conversation starts or resumes, by [`ToolBox::prepare`]
    /// (which the `Chat` driver calls once per run) or [`Prompt::init_tool`].
    /// Adding the tool to a [`ToolBox`] doesn't call it. Use this to set up
    /// initial context, instructions, or static content.
    ///
    /// # Note:
    /// - A resumed conversation calls it again, on a prompt that has what the
    ///   last call wrote: update that rather than adding to it.
    ///
    /// [`Prompt::init_tool`]: crate::Prompt::init_tool
    async fn on_init(
        &mut self,
        _prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }

    /// Called before each turn, by [`ToolBox::update_turn_context`] or
    /// [`Prompt::update_tool_context`].
    /// Use this to update dynamic context, recent state, or per-turn information.
    ///
    /// # Note:
    /// - The `Chat` driver calls it once per beat, before it takes the beat,
    ///   and not again for the requests that answer tool calls
    /// - Use for updating dynamic content like recent memories, current state
    /// - Should efficiently update existing content rather than appending
    ///
    /// [`Prompt::update_tool_context`]: crate::Prompt::update_tool_context
    async fn on_turn(
        &mut self,
        _prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }

    /// Called once when the tool is being torn down (e.g. at the end of a
    /// conversation, via
    /// [`ToolBox::teardown_tools`](crate::tool::ToolBox::teardown_tools)
    /// or [`Prompt::teardown_tool`]). Use this to release external resources a
    /// tool acquired in [`on_init`](Self::on_init) — close a connection, stop a
    /// subprocess, tear down a sandbox container.
    ///
    /// # Note:
    /// - Unlike [`on_init`](Self::on_init), teardown is **best-effort**: a
    ///   container's owner runs *every* tool's teardown even if an earlier one
    ///   errors, so a single failure can't leak the rest. Return an error to
    ///   report a problem, but don't rely on it halting other teardowns.
    /// - There is no async [`Drop`]; an explicit teardown is the contract.
    ///   Resource-owning tools may *also* keep a blocking `Drop` as a leak guard.
    ///
    /// [`Prompt::teardown_tool`]: crate::Prompt::teardown_tool
    async fn on_teardown(
        &mut self,
        _prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }

    /// Take this tool's [`Notifications`] stream, if it pushes. A tool that
    /// emits [`Content`] on its own schedule — a backgrounded job reporting in,
    /// a periodic reminder — returns its consumer end here; the driver drains it
    /// and seats each [`Notification`] at the first of its
    /// [`preferred_roles`](Notification::preferred_roles) the model supports
    /// (via [`Prompt::resolve_role`]).
    ///
    /// [`None`] (the default) means the tool does not push — or its consumer end
    /// has already been taken, since an `mpsc` channel has exactly one receiver.
    ///
    /// [`Prompt::resolve_role`]: crate::Prompt::resolve_role
    fn subscribe(&mut self) -> Option<Notifications> {
        None
    }
}

static_assertions::assert_obj_safe!(Tool);
// Ensure Tool is Send (but not Sync) for use in async contexts and ToolBox
static_assertions::assert_impl_all!(dyn Tool: Send);

/// `CustomMethodDef` definition for a [`Tool`] a [`Model`] can [`Use`] while
/// completing a [`prompt::Message`].
///
/// **Construction.** Don't build this with a struct literal — it is
/// `#[non_exhaustive]`, so the API can grow fields (as it has: `strict`,
/// `defer_loading`, `allowed_callers`) without breaking you. Use one of the
/// validated paths instead, all forward-compatible by construction:
///
/// - The [`#[tool]`](macro@tool) macro — preferred for new code; derives
///   the schema and definition from a typed function at compile time (see the
///   `strawberry` example and `tool::bash::rich`).
/// - [`CustomMethodDef::builder`] / [`MethodBuilder`] — the fluent, *validated*
///   path for a hand-written definition.
/// - [`CustomMethodDef::simple`] / [`with_string_param`](Self::with_string_param)
///   — quick constructors for trivial tools.
///
/// [`prompt::Message`]: crate::prompt::Message
/// [`Model`]: crate::model::ModelInfo
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(try_from = "received::Received")]
#[serde(rename = "tool")]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "CustomMethodDef"))]
pub struct CustomMethodDef {
    /// Name of the function. This should be in a `Tool::function` format.
    pub name: Cow<'static, str>,
    /// Description of the tool. The model will use this as documentation.
    /// Empty (then not sent) in a definition someone else wrote without one:
    /// the API takes that, but [`MethodBuilder::build`] doesn't.
    #[serde(default, skip_serializing_if = "str::is_empty")]
    pub description: Cow<'static, str>,
    /// Input schema for the tool. See [tool use guide] for more information.
    /// The schema is not validated by this crate but should conform to the
    /// [JSON Schema] specification.
    ///
    /// [tool use guide]: <https://docs.anthropic.com/en/docs/build-with-claude/tool-use>
    /// [JSON Schema]: <https://json-schema.org/>
    #[serde(rename = "input_schema")]
    pub schema: serde_json::Value,
    /// Set a cache breakpoint. See [`Prompt::cache`] for more information.
    ///
    /// [`Prompt::cache`] crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
    /// When `Some(true)`, enables [strict tool use] — the API uses
    /// grammar-constrained decoding so [`Use::input`] is guaranteed to
    /// validate against [`schema`]. Defaults to `None` (best-effort
    /// adherence only).
    ///
    /// Strict mode is compatible with [`Prompt::output_config`] — the API
    /// accepts both in the same request, but any given response turn
    /// emits either a `tool_use` block or the constrained output text,
    /// not both.
    ///
    /// [strict tool use]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/strict-tool-use>
    /// [`Use::input`]: crate::tool::Use::input
    /// [`schema`]: CustomMethodDef::schema
    /// [`Prompt::output_config`]: crate::Prompt::output_config
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// When `Some(true)`, the API may defer loading this tool's full definition
    /// until the model selects it (an optimization for large tool sets used
    /// with the tool-search tool). Defaults to `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, a streamed call's input arrives as it is generated
    /// ([fine-grained tool streaming]) rather than buffered and validated
    /// one argument at a time. `Some(false)` always buffers. Needs no beta
    /// flag.
    ///
    /// The API does not check the fragments, so they may not add up to valid
    /// JSON; assembling such a call ([`FilterExt::with_tool_use`]) is an
    /// [`Error::MessageAssembly`].
    ///
    /// [fine-grained tool streaming]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/fine-grained-tool-streaming>
    /// [`FilterExt::with_tool_use`]: crate::stream::FilterExt::with_tool_use
    /// [`Error::MessageAssembly`]: crate::stream::Error::MessageAssembly
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eager_input_streaming: Option<bool>,
    /// Example inputs that show the model how to call the tool: which optional
    /// fields go together, say, or a format. Each has to match the
    /// [`schema`](Self::schema), and costs its input tokens. Set with
    /// [`MethodBuilder::input_examples`]. See [tool use examples].
    ///
    /// [tool use examples]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools#providing-tool-use-examples>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_examples: Option<Vec<serde_json::Value>>,
    /// Which contexts may invoke this tool — the
    /// [`allowed_callers`](https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling)
    /// field. [`None`] (omitted) means the API's default of `["direct"]`. List
    /// [`AllowedCaller::code_execution_20260120`] to let the model call this
    /// tool from a code-execution container ([programmatic tool calling]).
    ///
    /// The docs advise choosing *one* caller per tool rather than enabling
    /// both; a `tool_choice` naming a tool whose callers omit `direct` is a
    /// `400`.
    ///
    /// Programmatic calling is incompatible with a few other knobs: a
    /// code-execution-callable tool cannot also set [`strict`](Self::strict)
    /// (`true`), `tool_choice` cannot *force* it, and
    /// `disable_parallel_tool_use` is unsupported alongside it.
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for CustomMethodDef {
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};

        // Can't panic because derived Serialize
        let mut payload = serde_json::to_value(self).unwrap();
        // Can't panic because we know it's an object. `retain` rather than
        // `remove`: the latter is `swap_remove` under `serde_json`'s
        // `preserve_order` backend (the `schema-order` feature) and would
        // scramble the rendered key order, including the schema's
        // `properties`.
        payload.as_object_mut().unwrap().retain(|key, _| {
            !matches!(
                key.as_str(),
                "cache_control"
                    | "strict"
                    | "defer_loading"
                    | "eager_input_streaming"
                    | "input_examples"
                    | "allowed_callers"
            )
        });

        if options.tool_use {
            Box::new(
                [
                    Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(
                        "json".into(),
                    ))),
                    // Can't panic because a `Value` always serializes
                    Event::Text(
                        serde_json::to_string_pretty(&payload).unwrap().into(),
                    ),
                    Event::End(TagEnd::CodeBlock),
                ]
                .into_iter(),
            )
        } else {
            Box::new(std::iter::empty())
        }
    }
}

/// Authoring: validates like [`MethodBuilder::build`], property order included.
impl TryFrom<MethodBuilder> for CustomMethodDef {
    type Error = ToolBuildError;

    fn try_from(
        builder: MethodBuilder,
    ) -> std::result::Result<Self, Self::Error> {
        builder.build()
    }
}

mod received {
    /// A [`MethodBuilder`](super::MethodBuilder) off the wire. Deserializing a
    /// [`CustomMethodDef`](super::CustomMethodDef) routes through this rather
    /// than `TryFrom<MethodBuilder>` so a received schema is only checked
    /// structurally: a prompt someone else wrote must still parse.
    #[derive(serde::Deserialize)]
    #[serde(transparent)]
    pub struct Received(pub(super) super::MethodBuilder);

    /// A [`MethodBuilder`](super::MethodBuilder)'s shape, narrowed by what
    /// `build_structural` checks: a non-empty `name`, and an `input_schema`
    /// that is a non-empty object whose `properties` (if any) is an object and
    /// `required` (if any) an array of strings. The one check a schema can't
    /// state — each `required` key names a property — stays the
    /// deserializer's.
    #[cfg(feature = "json-schema")]
    impl schemars::JsonSchema for Received {
        fn inline_schema() -> bool {
            true
        }

        fn schema_name() -> std::borrow::Cow<'static, str> {
            "CustomMethodDef".into()
        }

        fn json_schema(
            generator: &mut schemars::SchemaGenerator,
        ) -> schemars::Schema {
            let mut schema =
                <super::MethodBuilder as schemars::JsonSchema>::json_schema(
                    generator,
                );
            // None of this can panic, because the schema is always the one
            // derived for `MethodBuilder`: a struct, with these fields.
            let properties = schema
                .get_mut("properties")
                .and_then(serde_json::Value::as_object_mut)
                .expect("a struct schema has properties");
            properties["name"]["minLength"] = 1.into();
            let input = &mut properties["input_schema"];
            let structural = schemars::json_schema!({
                "type": "object",
                "minProperties": 1,
                "properties": {
                    "properties": { "type": "object" },
                    "required": {
                        "type": "array",
                        "items": { "type": "string" },
                    },
                },
            });
            for (keyword, value) in structural.as_object().into_iter().flatten()
            {
                input[keyword] = value.clone();
            }
            schema
        }
    }
}

#[doc(hidden)]
impl TryFrom<received::Received> for CustomMethodDef {
    type Error = ToolBuildError;

    fn try_from(
        received: received::Received,
    ) -> std::result::Result<Self, Self::Error> {
        received.0.build_structural()
    }
}

/// A builder for creating a [`CustomMethodDef`] with some basic validation. See
/// [`CustomMethodDef::builder`] to create one.
pub struct MethodBuilder {
    tool: CustomMethodDef,
}

// `CustomMethodDef` is `#[serde(try_from = "received::Received")]`, so
// deserializing one routes through `MethodBuilder::deserialize` and then
// `MethodBuilder::build_structural`. If we derived `Deserialize` on
// `MethodBuilder`, serde would generate an impl that defers to
// `CustomMethodDef::deserialize`, which in turn calls back into
// `MethodBuilder::deserialize` — an infinite loop. So we hand-roll it via
// a private `Foreign` helper struct that owns the actual field mapping.
// Every public field on `CustomMethodDef` must have a matching entry here.
//
// `Foreign` also serves as the accepted wire shape for the `json-schema`
// feature (a `CustomMethodDef`'s deserialize schema is `Received`'s, which is
// this), so its fields carry docs for the generated schema.
#[derive(Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "CustomMethodDef"))]
struct Foreign {
    /// Name of the tool.
    name: Cow<'static, str>,
    /// Description of the tool. The model uses this as documentation.
    #[serde(default)]
    description: Cow<'static, str>,
    /// JSON Schema for the tool's input.
    input_schema: serde_json::Value,
    /// A cache breakpoint.
    #[serde(default)]
    cache_control: Option<crate::prompt::message::CacheControl>,
    /// Whether to enable strict (grammar-constrained) tool use.
    #[serde(default)]
    strict: Option<bool>,
    /// Whether the API may defer loading this tool's full definition.
    #[serde(default)]
    defer_loading: Option<bool>,
    /// Whether a streamed call's input arrives unbuffered and unvalidated.
    #[serde(default)]
    eager_input_streaming: Option<bool>,
    /// Example inputs, each matching the `input_schema`.
    #[serde(default)]
    input_examples: Option<Vec<serde_json::Value>>,
    /// Which contexts may invoke this tool.
    #[serde(default)]
    allowed_callers: Option<Vec<AllowedCaller>>,
}

impl<'de> Deserialize<'de> for MethodBuilder {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let foreign = Foreign::deserialize(deserializer)?;

        let Foreign {
            name,
            description,
            input_schema,
            cache_control,
            strict,
            defer_loading,
            eager_input_streaming,
            input_examples,
            allowed_callers,
        } = foreign;

        Ok(MethodBuilder {
            tool: CustomMethodDef {
                name,
                description,
                schema: input_schema,
                cache_control,
                strict,
                defer_loading,
                eager_input_streaming,
                input_examples,
                allowed_callers,
            },
        })
    }
}

/// The accepted wire shape: what [`MethodBuilder`]'s `Deserialize` reads.
#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for MethodBuilder {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "MethodBuilder".into()
    }

    fn json_schema(
        generator: &mut schemars::SchemaGenerator,
    ) -> schemars::Schema {
        <Foreign as schemars::JsonSchema>::json_schema(generator)
    }
}

impl MethodBuilder {
    /// Set the description for the tool.
    pub fn description(
        mut self,
        description: impl Into<Cow<'static, str>>,
    ) -> Self {
        self.tool.description = description.into();
        self
    }

    /// Set the [`strict`] flag on the [`CustomMethodDef`], enabling [strict tool
    /// use] (grammar-constrained decoding of tool inputs).
    ///
    /// [`strict`]: CustomMethodDef::strict
    /// [strict tool use]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.tool.strict = Some(strict);
        self
    }

    /// Set the [`defer_loading`] flag on the [`CustomMethodDef`], allowing the API to
    /// defer loading this tool's definition until the model selects it.
    ///
    /// [`defer_loading`]: CustomMethodDef::defer_loading
    pub fn defer_loading(mut self, defer_loading: bool) -> Self {
        self.tool.defer_loading = Some(defer_loading);
        self
    }

    /// Set the [`eager_input_streaming`] flag on the [`CustomMethodDef`], to
    /// stream a call's input as it is generated.
    ///
    /// [`eager_input_streaming`]: CustomMethodDef::eager_input_streaming
    pub fn eager_input_streaming(mut self, eager: bool) -> Self {
        self.tool.eager_input_streaming = Some(eager);
        self
    }

    /// Set the [`input_examples`] — inputs that show the model how to call the
    /// tool — from anything that serializes to one. An empty iterator clears
    /// them.
    ///
    /// ```
    /// use misanthropic::tool::CustomMethodDef;
    ///
    /// #[derive(serde::Serialize)]
    /// struct Search {
    ///     query: &'static str,
    ///     #[serde(skip_serializing_if = "Option::is_none")]
    ///     lang: Option<&'static str>,
    /// }
    ///
    /// let search = CustomMethodDef::builder("search")
    ///     .description("Search the docs.")
    ///     .string_param("query", "What to look for.", true)
    ///     .string_param("lang", "Two letters. Any language if left out.", false)
    ///     .input_examples([
    ///         Search { query: "cache ttl", lang: Some("en") },
    ///         Search { query: "Kontingent", lang: None },
    ///     ])?
    ///     .build()?;
    /// # assert_eq!(search.input_examples.unwrap()[1].as_object().unwrap().len(), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// Not checked against the schema: the API answers most mismatches with
    /// a 400.
    ///
    /// # Errors
    /// If an example fails to serialize.
    ///
    /// [`input_examples`]: CustomMethodDef::input_examples
    pub fn input_examples<T>(
        mut self,
        examples: impl IntoIterator<Item = T>,
    ) -> std::result::Result<Self, serde_json::Error>
    where
        T: Serialize,
    {
        let examples = examples
            .into_iter()
            .map(serde_json::to_value)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        self.tool.input_examples = (!examples.is_empty()).then_some(examples);
        Ok(self)
    }

    /// Set [`allowed_callers`] — the contexts that may invoke this tool — from
    /// any iterator of [`AllowedCaller`]. An empty iterator clears it back to
    /// the API default (`["direct"]`). For the common "callable only from a
    /// code-execution container" case, see [`programmatic`](Self::programmatic).
    ///
    /// The API guides the model by it but doesn't block other calls, so it is
    /// [no security boundary]: be ready for a direct call.
    ///
    /// [no security boundary]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling#the-allowed-callers-field>
    /// [`allowed_callers`]: CustomMethodDef::allowed_callers
    pub fn allowed_callers(
        mut self,
        callers: impl IntoIterator<Item = AllowedCaller>,
    ) -> Self {
        let callers: Vec<_> = callers.into_iter().collect();
        self.tool.allowed_callers = (!callers.is_empty()).then_some(callers);
        self
    }

    /// Mark this tool callable only from a `code_execution_20260120` container
    /// ([programmatic tool calling]) — shorthand for
    /// [`allowed_callers`]\([`[AllowedCaller::code_execution_20260120()]`]).
    ///
    /// [`allowed_callers`]: Self::allowed_callers
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    pub fn programmatic(self) -> Self {
        self.allowed_callers([AllowedCaller::code_execution_20260120()])
    }

    /// Set a cache breakpoint at this [`CustomMethodDef`] by setting [`cache_control`] to
    /// [`Ephemeral`]. See [`Prompt::cache`] for more information.
    ///
    /// [`cache_control`]: CustomMethodDef::cache_control
    /// [`Ephemeral`]: crate::prompt::message::CacheControl::Ephemeral
    /// [`Prompt::cache`]: crate::prompt::Prompt::cache
    pub fn cache(mut self) -> Self {
        self.tool.cache_control =
            Some(crate::prompt::message::CacheControl::ephemeral());
        self
    }

    /// Set the [`CustomMethodDef::schema`]. The schema should be a JSON Schema
    /// object conforming to the [JSON Schema] specification like the following
    /// example:
    ///
    /// ```json
    /// {
    ///     "type": "object",
    ///     "properties": {
    ///         "letter": {
    ///             "type": "string",
    ///             "description": "The letter to count"
    ///         },
    ///         "string": {
    ///             "type": "string",
    ///             "description": "The string to count letters in"
    ///         }
    ///     },
    ///     "required": ["letter", "string"]
    /// }
    /// ```
    ///
    /// NOTE: [`build`] checks only that the schema is a non-empty object and
    /// that each `required` key is one of its `properties` (both may be left
    /// out), and with `schema-order-check` their order. This does not
    /// guarantee that the schema will be accepted by the API or that the agent
    /// will be able to use the tool.
    ///
    /// [JSON Schema]: <https://json-schema.org/>
    /// [`build`]: MethodBuilder::build
    // TODO: This could be improved by using a JSON Schema library.
    pub fn schema(mut self, schema: serde_json::Value) -> Self {
        self.tool.schema = schema;
        self
    }

    /// Add a string parameter to the schema.
    pub fn string_param(
        self,
        name: &str,
        description: &str,
        required: bool,
    ) -> Self {
        self.add_param(name, description, "string", required)
    }

    /// Add a number parameter to the schema.
    pub fn number_param(
        self,
        name: &str,
        description: &str,
        required: bool,
    ) -> Self {
        self.add_param(name, description, "number", required)
    }

    /// Add a boolean parameter to the schema.
    pub fn boolean_param(
        self,
        name: &str,
        description: &str,
        required: bool,
    ) -> Self {
        self.add_param(name, description, "boolean", required)
    }

    /// Helper method to add a parameter to the schema.
    fn add_param(
        mut self,
        name: &str,
        description: &str,
        param_type: &str,
        required: bool,
    ) -> Self {
        // Initialize schema if it's null
        if self.tool.schema.is_null() {
            self.tool.schema = ObjectSchema::default().into_value();
        }

        // Either key can be missing from a `schema` of the caller's. One of
        // the wrong type is for `build` to refuse.
        let Some(schema) = self.tool.schema.as_object_mut() else {
            return self;
        };
        if let Some(properties) = schema
            .entry("properties")
            .or_insert_with(|| serde_json::Map::new().into())
            .as_object_mut()
        {
            properties.insert(
                name.to_string(),
                Property {
                    kind: param_type,
                    description,
                }
                .into_value(),
            );
        }
        if required
            && let Some(names) = schema
                .entry("required")
                .or_insert_with(|| Vec::<String>::new().into())
                .as_array_mut()
        {
            names.push(name.into());
        }

        self
    }

    /// This will build the [`CustomMethodDef`] without checking any of the fields. This is
    /// recommended only with static strings.
    pub fn build_unchecked(self) -> CustomMethodDef {
        self.tool
    }

    /// Structural checks on an input schema: an object whose `required` keys
    /// all name `properties`. Property order is `check_property_order`'s.
    fn is_valid_input_schema(
        schema: &serde_json::Value,
    ) -> std::result::Result<(), Cow<'static, str>> {
        let obj = if let Some(obj) = schema.as_object() {
            if obj.is_empty() {
                return Err("Input `schema` is an empty object.".into());
            }

            obj
        } else {
            // Can't panic because a `Value` always serializes, here and below
            return Err(format!(
                "Input `schema` not an object: `{}`",
                serde_json::to_string_pretty(schema).unwrap(),
            )
            .into());
        };

        // `properties` is optional: a no-arg method (e.g. a `clear` with no
        // fields) has none. Validate its shape only when present, treating
        // absence as an empty property set.
        let empty = serde_json::Map::new();
        let properties = match obj.get("properties") {
            Some(serde_json::Value::Object(o)) => o,
            Some(_) => return Err("`properties` must be an object.".into()),
            None => &empty,
        };

        // `required` is optional per JSON Schema. Validate only when present;
        // every listed key must exist in `properties`.
        match obj.get("required") {
            None => Ok(()),
            Some(serde_json::Value::Array(keys)) => keys
                .iter()
                .try_for_each(|key| match key.as_str() {
                    Some(key) if properties.contains_key(key) => Ok(()),
                    Some(key) => Err(format!(
                        "`required` key `{key}` not found in `properties`.",
                    )),
                    None => Err(format!(
                        "`required` key not a string: `{}`",
                        serde_json::to_string(key).unwrap()
                    )),
                })
                .map_err(Into::into),
            Some(required) => Err(format!(
                "Input `schema` `required` not an array: `{}`",
                serde_json::to_string(required).unwrap()
            )
            .into()),
        }
    }

    /// Reject a required property declared after an optional one: Anthropic
    /// generates in `properties` order, an engine following the
    /// structured-outputs docs hoists required properties first, so only
    /// required-first reads the same everywhere — and order changes what the
    /// model generates. Top-level only, and only faithful under
    /// `preserve_order` (which `schema-order-check` enables via
    /// `schema-order`). Assumes `is_valid_input_schema` passed.
    #[cfg(feature = "schema-order-check")]
    fn check_property_order(
        schema: &serde_json::Value,
    ) -> std::result::Result<(), String> {
        let empty = serde_json::Map::new();
        let properties = schema
            .get("properties")
            .and_then(|p| p.as_object())
            .unwrap_or(&empty);
        let required: Vec<&str> = schema
            .get("required")
            .and_then(|r| r.as_array())
            .into_iter()
            .flatten()
            .filter_map(|key| key.as_str())
            .collect();
        let is_required = |key: &&String| required.contains(&key.as_str());
        let mut keys = properties.keys();
        let Some(optional) = keys.by_ref().find(|k| !is_required(k)) else {
            return Ok(());
        };
        match keys.find(is_required) {
            None => Ok(()),
            Some(late) => Err(format!(
                "required property `{late}` is declared after optional \
                 property `{optional}`. Declare every required property \
                 before any optional one (or disable the \
                 `schema-order-check` feature): it's the one layout every \
                 engine generates in the same order, and field order \
                 changes what the model generates."
            )),
        }
    }

    /// `check_property_order` on a built `def` (a no-op without
    /// `schema-order-check`), appending `hint` — the caller's own escape
    /// hatch — to the error.
    fn check_order(
        def: CustomMethodDef,
        hint: &str,
    ) -> std::result::Result<CustomMethodDef, ToolBuildError> {
        #[cfg(not(feature = "schema-order-check"))]
        let _ = hint;
        #[cfg(feature = "schema-order-check")]
        if let Err(message) = Self::check_property_order(&def.schema) {
            crate::utils::cold_path();
            return Err(ToolBuildError::InvalidInputSchema {
                message: format!("{message}{hint}").into(),
                schema: def.schema,
            });
        }
        Ok(def)
    }

    /// Structural validation only: what a *received* definition gets. The API
    /// doesn't require a description, so neither does this.
    fn build_structural(
        self,
    ) -> std::result::Result<CustomMethodDef, ToolBuildError> {
        if self.tool.name.is_empty() {
            crate::utils::cold_path();
            return Err(ToolBuildError::EmptyName);
        }

        if self.tool.schema.is_null() {
            crate::utils::cold_path();
            return Err(ToolBuildError::EmptyInputSchema);
        }

        if let Err(err_msg) = Self::is_valid_input_schema(&self.tool.schema) {
            crate::utils::cold_path();
            return Err(ToolBuildError::InvalidInputSchema {
                message: err_msg,
                schema: self.tool.schema,
            });
        }

        Ok(self.tool)
    }

    /// [`Self::build`] without its escape-hatch hint, for surfaces where
    /// [`Self::build_unchecked`] isn't the caller's to reach for.
    pub(crate) fn build_checked(
        self,
        hint: &str,
    ) -> std::result::Result<CustomMethodDef, ToolBuildError> {
        let def = self.build_structural()?;
        if def.description.is_empty() {
            crate::utils::cold_path();
            return Err(ToolBuildError::EmptyDescription);
        }
        Self::check_order(def, hint)
    }

    /// Build the [`CustomMethodDef`], with some basic validation on the
    /// fields. This does not guarantee that the API will accept it.
    ///
    /// With `schema-order-check` (default), a required property declared after
    /// an optional one is an error: required-first is the one layout every
    /// engine generates in the same order, and field order changes what the
    /// model generates — subtly, and more so on smaller models. See
    /// [`Self::build_unchecked`] to send a schema as-is.
    ///
    /// This is the *authoring* check. A received definition —
    /// deserialized, or via [`CustomMethodDef::try_from`] a `Value` — is only
    /// checked structurally, so a prompt written elsewhere still parses.
    ///
    /// # Errors
    /// If the name, the description or the schema is unset or empty, or the
    /// schema is [invalid](ToolBuildError::InvalidInputSchema).
    pub fn build(self) -> std::result::Result<CustomMethodDef, ToolBuildError> {
        self.build_checked(
            " To send it as-is, use `MethodBuilder::build_unchecked()`.",
        )
    }
}

/// Why a [`CustomMethodDef`] failed to build: from a [`MethodBuilder`], or from
/// [`CustomMethodDef::try_from_checked`].
#[derive(Debug, thiserror::Error)]
#[allow(missing_docs)]
#[non_exhaustive]
pub enum ToolBuildError {
    #[error("Name unset.")]
    EmptyName,
    #[error("Description unset.")]
    EmptyDescription,
    #[error("Input schema unset.")]
    EmptyInputSchema,
    #[error("Invalid input schema because: {message}")]
    InvalidInputSchema {
        schema: serde_json::Value,
        message: Cow<'static, str>,
    },
    /// The value didn't (de)serialize as a tool definition (e.g. a missing
    /// `name`), in [`CustomMethodDef::try_from_checked`].
    #[error("Invalid tool definition: {0}")]
    Json(#[from] serde_json::Error),
}

impl CustomMethodDef {
    /// Use a builder to create a new tool with some very basic validation.
    pub fn builder(name: impl Into<Cow<'static, str>>) -> MethodBuilder {
        MethodBuilder {
            tool: CustomMethodDef {
                name: name.into(),
                description: Cow::Owned(String::new()),
                schema: serde_json::Value::Null,
                cache_control: None,
                strict: None,
                defer_loading: None,
                eager_input_streaming: None,
                input_examples: None,
                allowed_callers: None,
            },
        }
    }

    /// Create a simple method with just a name and description.
    /// Uses an empty object schema with no required fields.
    pub fn simple(
        name: impl Into<Cow<'static, str>>,
        description: impl Into<Cow<'static, str>>,
    ) -> Self {
        CustomMethodDef {
            name: name.into(),
            description: description.into(),
            schema: ObjectSchema::default().into_value(),
            cache_control: None,
            strict: None,
            defer_loading: None,
            eager_input_streaming: None,
            input_examples: None,
            allowed_callers: None,
        }
    }

    /// Create a method that takes a single string parameter.
    pub fn with_string_param(
        name: impl Into<Cow<'static, str>>,
        description: impl Into<Cow<'static, str>>,
        param_name: &str,
        param_description: &str,
        required: bool,
    ) -> Self {
        let schema = ObjectSchema {
            kind: "object",
            properties: [(
                param_name,
                Property {
                    kind: "string",
                    description: param_description,
                },
            )]
            .into(),
            required: if required { vec![param_name] } else { vec![] },
        };

        CustomMethodDef {
            name: name.into(),
            description: description.into(),
            schema: schema.into_value(),
            cache_control: None,
            strict: None,
            defer_loading: None,
            eager_input_streaming: None,
            input_examples: None,
            allowed_callers: None,
        }
    }

    /// Create a cache breakpoint at this [`CustomMethodDef`] by setting [`cache_control`]
    /// to [`Ephemeral`]. See [`Prompt::cache`] for more information.
    ///
    /// Uses the default 5-minute TTL. For a 1-hour TTL, use
    /// [`cache_1h`](Self::cache_1h).
    ///
    /// [`cache_control`]: Self::cache_control
    /// [`Ephemeral`]: crate::prompt::message::CacheControl::Ephemeral
    /// [`Prompt::cache`]: crate::prompt::Prompt::cache
    pub fn cache(&mut self) -> &mut Self {
        self.cache_with(crate::prompt::message::CacheControl::ephemeral())
    }

    /// Create a 1-hour cache breakpoint at this [`CustomMethodDef`]. Behaves
    /// identically to [`cache`](Self::cache) but uses
    /// [`CacheControl::one_hour`](crate::prompt::message::CacheControl::one_hour).
    pub fn cache_1h(&mut self) -> &mut Self {
        self.cache_with(crate::prompt::message::CacheControl::one_hour())
    }

    /// Create a cache breakpoint at this [`CustomMethodDef`] with a caller-provided
    /// [`CacheControl`](crate::prompt::message::CacheControl).
    pub fn cache_with(
        &mut self,
        cache_control: crate::prompt::message::CacheControl,
    ) -> &mut Self {
        self.cache_control = Some(cache_control);
        self
    }

    /// Returns true if the [`CustomMethodDef`] has a cache breakpoint set (if
    /// `cache_control` is [`Some`]).
    pub fn is_cached(&self) -> bool {
        self.cache_control.is_some()
    }

    /// Set the [`strict`] flag on the [`CustomMethodDef`], enabling [strict tool
    /// use]. See [`MethodBuilder::strict`] for the builder variant.
    ///
    /// [`strict`]: CustomMethodDef::strict
    /// [strict tool use]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(&mut self, strict: bool) -> &mut Self {
        self.strict = Some(strict);
        self
    }

    /// Returns `true` if [strict tool use] is enabled on this [`CustomMethodDef`].
    ///
    /// [strict tool use]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/strict-tool-use>
    pub fn is_strict(&self) -> bool {
        self.strict == Some(true)
    }

    /// Try to convert from a serializable value to a [`CustomMethodDef`]. Like
    /// `try_from` a `Value`, the schema is received as written; see
    /// [`Self::try_from_checked`] to hold it to [`MethodBuilder::build`]'s bar.
    // A blanket impl for TryFrom<T> where T: Serialize would be nice but it
    // would conflict with the blanket impl for TryFrom<Value> where Value:
    // Serialize. This is a bit of a hack but it works.
    pub fn from_serializable<T>(
        value: T,
    ) -> std::result::Result<CustomMethodDef, serde_json::Error>
    where
        T: Serialize,
    {
        let value = serde_json::to_value(value)?;
        value.try_into()
    }

    /// Import a definition someone else wrote, validated as if you'd authored
    /// it with [`MethodBuilder::build`] — so with `schema-order-check`
    /// (default), an interleaved schema is an error. The receive paths
    /// ([`from_serializable`](Self::from_serializable), `try_from` a `Value`,
    /// deserializing a [`Prompt`]) accept it as written. Errors are
    /// [`ToolBuildError`]s: [`Json`](ToolBuildError::Json) if `value` isn't
    /// a tool definition at all.
    ///
    /// ```
    /// # use misanthropic::tool::CustomMethodDef;
    /// let search = serde_json::json!({
    ///     "name": "search",
    ///     "description": "Search the docs.",
    ///     "input_schema": {
    ///         "type": "object",
    ///         "properties": {
    ///             "query": { "type": "string" },
    ///             "limit": { "type": "integer" },
    ///             "lang": { "type": "string" },
    ///         },
    ///         "required": ["query", "lang"],
    ///     },
    /// });
    ///
    /// assert!(CustomMethodDef::try_from(search.clone()).is_ok());
    /// #[cfg(feature = "schema-order-check")]
    /// assert!(CustomMethodDef::try_from_checked(search).is_err());
    /// ```
    pub fn try_from_checked<T>(
        value: T,
    ) -> std::result::Result<CustomMethodDef, ToolBuildError>
    where
        T: Serialize,
    {
        serde_json::to_value(value)
            .and_then(serde_json::from_value::<MethodBuilder>)
            .inspect_err(|_| crate::utils::cold_path())?
            .build_checked(
                " To accept it as written, use `CustomMethodDef::try_from`.",
            )
    }
}

/// Receiving: structural validation only, so third-party tool JSON parses as
/// written. See [`CustomMethodDef::try_from_checked`] for the authoring checks.
impl TryFrom<serde_json::Value> for CustomMethodDef {
    type Error = serde_json::Error;

    fn try_from(
        value: serde_json::Value,
    ) -> std::result::Result<Self, Self::Error> {
        let builder: MethodBuilder = serde_json::from_value(value)?;
        builder.build_structural().map_err(serde::de::Error::custom)
    }
}

/// Who invoked a tool: the `caller` field surfaced by [programmatic tool
/// calling] on [`Use`] and the server-tool `*_tool_result`
/// [`Block`](crate::prompt::message::Block)s. [`Direct`] is the model calling
/// the tool itself; a code-execution variant means a code-execution container
/// called it on the model's behalf, carrying the `srvtoolu_` id of that call.
///
/// Modeled like [`model::Model`](crate::model::Model): recognized shapes are typed in
/// [`KnownCaller`], and anything else is preserved verbatim in [`Self::Other`]
/// so an unrecognized future caller type still round-trips rather than failing
/// to deserialize a real response.
///
/// [`Direct`]: KnownCaller::Direct
/// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(untagged)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub enum Caller {
    /// A caller shape this crate recognizes.
    Known(KnownCaller),
    /// A caller type not yet modeled, preserved verbatim so it round-trips.
    Other(serde_json::Value),
}

/// The recognized [`Caller`] shapes, distinguished by the wire `type`.
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
// `KnownCallerKind`: fieldless mirror for the wire-coverage gate
// (`tests::wire_coverage`), so each known caller shape is forced into a fixture.
// `cfg_attr(test)`-gated — `strum` stays a dev-dep; the kind exists only in test.
#[cfg_attr(test, derive(strum::EnumDiscriminants))]
#[cfg_attr(
    test,
    strum_discriminants(name(KnownCallerKind), derive(strum::EnumIter, Hash))
)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum KnownCaller {
    /// The model called the tool directly (traditional tool use).
    #[serde(rename = "direct")]
    Direct,
    /// A `code_execution_20250825` container called the tool programmatically.
    #[serde(rename = "code_execution_20250825")]
    CodeExecution20250825 {
        /// The `server_tool_use` id of the code-execution call.
        tool_id: Cow<'static, str>,
    },
    /// A `code_execution_20260120` container called the tool programmatically.
    #[serde(rename = "code_execution_20260120")]
    CodeExecution20260120 {
        /// The `server_tool_use` id of the code-execution call.
        tool_id: Cow<'static, str>,
    },
}

impl Caller {
    /// The error that names this caller, if it is an [`Other`](Self::Other).
    pub(crate) fn unknown(&self) -> Option<crate::response::UnknownError> {
        match self {
            Self::Other(raw) => Some(crate::response::UnknownError::Caller {
                kind: crate::response::unknown::kind_of(raw),
            }),
            Self::Known(_) => None,
        }
    }

    /// The model called the tool directly (traditional tool use). Equivalent
    /// to the API omitting the `caller` field; see [`KnownCaller::Direct`].
    pub fn direct() -> Self {
        Self::Known(KnownCaller::Direct)
    }

    /// The `srvtoolu_` id of the server-tool call (a code-execution
    /// container) that made this call; `None` for a direct call. An
    /// unmodeled caller is read from its raw `tool_id`, if it has one.
    pub fn tool_id(&self) -> Option<&str> {
        match self {
            Self::Known(KnownCaller::Direct) => None,
            Self::Known(
                KnownCaller::CodeExecution20250825 { tool_id }
                | KnownCaller::CodeExecution20260120 { tool_id },
            ) => Some(tool_id),
            Self::Other(raw) => raw.get("tool_id")?.as_str(),
        }
    }

    /// A `code_execution_20260120` container called the tool programmatically,
    /// carrying the `srvtoolu_` id of the code-execution call. See
    /// [`KnownCaller::CodeExecution20260120`].
    pub fn code_execution_20260120(
        tool_id: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::Known(KnownCaller::CodeExecution20260120 {
            tool_id: tool_id.into(),
        })
    }

    /// A `code_execution_20250825` container called the tool programmatically,
    /// carrying the `srvtoolu_` id of the code-execution call. See
    /// [`KnownCaller::CodeExecution20250825`].
    pub fn code_execution_20250825(
        tool_id: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::Known(KnownCaller::CodeExecution20250825 {
            tool_id: tool_id.into(),
        })
    }
}

/// A *context* that may invoke a tool, named in a [`CustomMethodDef`]'s
/// [`allowed_callers`](CustomMethodDef::allowed_callers) to opt that tool into
/// [programmatic tool calling]. Unlike [`Caller`] (which reports who *did*
/// call a tool and carries the `srvtoolu_` id), this is the bare *kind* a tool
/// definition permits — no id.
///
/// Modeled like [`Caller`]/[`model::Model`](crate::model::Model): recognized kinds
/// are typed in [`KnownAllowedCaller`], and anything else is preserved verbatim
/// in [`Self::Other`] so a future, API-versioned caller token still round-trips.
///
/// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(untagged)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq, Eq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub enum AllowedCaller {
    /// A caller kind this crate recognizes.
    Known(KnownAllowedCaller),
    /// A caller token not yet modeled, preserved verbatim so it round-trips.
    Other(String),
}

/// The recognized [`AllowedCaller`] kinds, each serialized as its bare wire
/// string (`"direct"`, `"code_execution_20260120"`, …).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq, Eq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum KnownAllowedCaller {
    /// The model may call the tool directly. The default the API assumes when
    /// `allowed_callers` is omitted.
    #[serde(rename = "direct")]
    Direct,
    /// The model may call the tool from a `code_execution_20260120` container.
    #[serde(rename = "code_execution_20260120")]
    CodeExecution20260120,
    /// The model may call the tool from a `code_execution_20250825` container.
    #[serde(rename = "code_execution_20250825")]
    CodeExecution20250825,
    /// Interchangeable with [`Self::CodeExecution20260120`], whichever
    /// [`CodeExecutionVersion`] the request declares. A [`Caller`] always
    /// reports `code_execution_20260120`.
    #[serde(rename = "code_execution_20260521")]
    CodeExecution20260521,
}

impl AllowedCaller {
    /// The model may call the tool directly. See [`KnownAllowedCaller::Direct`].
    ///
    /// `const` so it composes in the [`ALLOWED_CALLERS`] slice the `#[tool]`
    /// macro emits.
    ///
    /// [`ALLOWED_CALLERS`]: crate::tool::ToolArgs::ALLOWED_CALLERS
    pub const fn direct() -> Self {
        Self::Known(KnownAllowedCaller::Direct)
    }

    /// The model may call the tool from a `code_execution_20260120` container.
    /// See [`KnownAllowedCaller::CodeExecution20260120`].
    pub const fn code_execution_20260120() -> Self {
        Self::Known(KnownAllowedCaller::CodeExecution20260120)
    }

    /// The model may call the tool from a `code_execution_20250825` container.
    /// See [`KnownAllowedCaller::CodeExecution20250825`].
    pub const fn code_execution_20250825() -> Self {
        Self::Known(KnownAllowedCaller::CodeExecution20250825)
    }

    /// The model may call the tool from a `code_execution_20260521` container.
    /// See [`KnownAllowedCaller::CodeExecution20260521`].
    pub const fn code_execution_20260521() -> Self {
        Self::Known(KnownAllowedCaller::CodeExecution20260521)
    }
}

/// `CustomMethodDef` [`Use`] of the model. This should be handled and a response sent
/// back in a [`Block::ToolResult`].
///
/// [`Block::ToolResult`]: crate::prompt::message::Block::ToolResult
#[cfg_attr(
    not(feature = "markdown"),
    derive(derive_more::Display),
    display("\n````json\n{}\n````\n", serde_json::to_string_pretty(self).unwrap())
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ToolUse"))]
#[non_exhaustive]
pub struct Use {
    /// Unique Id for this tool call.
    ///
    /// ## Notes
    /// - This does not have to be a real id. In your examples you can use any
    ///   string so long as it matches a [`tool::Result::tool_use_id`].
    ///
    /// [`tool::Result::tool_use_id`]: crate::tool::Result::tool_use_id
    pub id: Cow<'static, str>,
    /// Name of the tool.
    pub name: Cow<'static, str>,
    /// Input for the tool.
    pub input: serde_json::Value,
    /// The [client toolset] whose member [`name`](Self::name) is:
    /// `"computer"` or `"browser"`. Dispatch on the pair, as the two share
    /// member names and a custom tool can take one. The [`Result`] must echo
    /// it: [`Self::result`] does.
    ///
    /// [client toolset]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-reference#client-toolsets>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolset_name: Option<Cow<'static, str>>,
    /// Use prompt caching. See [`Prompt::cache`] for more information.
    ///
    /// [`Prompt::cache`]: crate::prompt::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
    /// How this tool was invoked, surfaced by [programmatic tool calling].
    /// [`None`] on a tool the model called directly (equivalent to
    /// [`Caller::Known`]\([`KnownCaller::Direct`]); the API omits the field
    /// in that case). A code-execution variant means a container called the
    /// tool on the model's behalf, carrying the `srvtoolu_` id of that call.
    ///
    /// ## Answering a programmatic call
    ///
    /// You fulfill a code-execution call exactly like a direct one — run the
    /// tool, send a [`tool::Result`](crate::tool::Result) — with two caveats:
    /// the user turn answering it must contain **only** `tool_result` blocks
    /// (no trailing text; the API rejects a mix), and you must resume the same
    /// container via [`Prompt::container`](crate::Prompt::container) within
    /// about 4 minutes of the call, when it [times out]. See
    /// [`ServerMethodDef::code_execution`].
    ///
    /// [times out]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling#container-lifecycle>
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller: Option<Caller>,
}

impl Use {
    /// Construct a tool [`Use`] for tool `name` with `input` — the semantic
    /// half of a tool call (*which* tool, with *what* arguments). The two
    /// fields that actually drive the model.
    ///
    /// The [`id`](Self::id) defaults to empty; set it with
    /// [`with_id`](Self::with_id) before echoing a constructed call back as
    /// assistant history, so a [`tool::Result`](crate::tool::Result) can
    /// reference it. A `Use` *received* from the API always carries its id.
    /// [`caller`](Self::caller) and [`cache_control`](Self::cache_control)
    /// likewise default to [`None`]; set the caller with
    /// [`with_caller`](Self::with_caller).
    pub fn new(
        name: impl Into<Cow<'static, str>>,
        input: serde_json::Value,
    ) -> Self {
        Self {
            id: Cow::Borrowed(""),
            name: name.into(),
            input,
            toolset_name: None,
            cache_control: None,
            caller: None,
        }
    }

    /// Set the [`toolset_name`](Self::toolset_name), making this a call to
    /// that toolset's member.
    #[must_use]
    pub fn with_toolset_name(
        mut self,
        toolset_name: impl Into<Cow<'static, str>>,
    ) -> Self {
        self.toolset_name = Some(toolset_name.into());
        self
    }

    /// Answer this call: a [`Result`] with its [`id`](Self::id) and
    /// [`toolset_name`](Self::toolset_name). Chain [`Result::error`] for a
    /// failure.
    ///
    /// ```
    /// use misanthropic::tool::Use;
    ///
    /// let call = Use::new("left_click", serde_json::Value::Null)
    ///     .with_id("toolu_1")
    ///     .with_toolset_name("computer");
    /// let result = call.result("OK");
    /// assert_eq!(result.tool_use_id, "toolu_1");
    /// assert_eq!(result.toolset_name.as_deref(), Some("computer"));
    /// ```
    pub fn result(&self, content: impl Into<Content>) -> Result {
        self.answer(Result::new(self.id.clone(), content))
    }

    /// Answer this call with a failure: [`Result::failed`], with its
    /// [`toolset_name`](Self::toolset_name).
    pub fn failed(&self, reason: impl Into<crate::Text>) -> Result {
        self.answer(Result::failed(self.id.clone(), reason))
    }

    /// `result` of this call, naming its toolset.
    fn answer(&self, result: Result) -> Result {
        Result {
            toolset_name: self.toolset_name.clone(),
            ..result
        }
    }

    /// Answer this call without running it, because an earlier call of the
    /// same toolset failed. The calls of one turn are a [batch]: run them in
    /// order, stop at the first failure, and answer each of the rest so.
    ///
    /// [batch]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool#batch-actions>
    pub fn not_executed(&self) -> Result {
        // Each toolset asks for its own words, exactly.
        self.result(match self.toolset_name.as_deref() {
            Some("computer") => {
                "Not executed: an earlier computer action in this turn failed."
            }
            _ => "Not executed: an earlier action in this turn failed.",
        })
        .error()
    }

    /// Set the [`id`](Self::id). Required before echoing a constructed call
    /// back as assistant history; see [`new`](Self::new).
    #[must_use]
    pub fn with_id(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        self.id = id.into();
        self
    }

    /// Set the [`caller`](Self::caller), marking *how* this tool was invoked
    /// (e.g. [programmatically] from a code-execution container). See
    /// [`Caller`].
    ///
    /// [programmatically]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    #[must_use]
    pub fn with_caller(mut self, caller: Caller) -> Self {
        self.caller = Some(caller);
        self
    }
}

impl TryFrom<serde_json::Value> for Use {
    type Error = serde_json::Error;

    fn try_from(
        value: serde_json::Value,
    ) -> std::result::Result<Self, Self::Error> {
        serde_json::from_value(value)
    }
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for Use {
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};

        if options.tool_use && options.readable_tools {
            // **Tool call** `name` (`id`), then the input alone
            Box::new(
                [
                    Event::Start(Tag::Paragraph),
                    Event::Start(Tag::Strong),
                    Event::Text("Tool call".into()),
                    Event::End(TagEnd::Strong),
                    Event::Text(" ".into()),
                    Event::Code(match &self.toolset_name {
                        Some(set) => format!("{set}.{}", self.name).into(),
                        None => self.name.as_ref().into(),
                    }),
                    Event::Text(" (".into()),
                    Event::Code(self.id.as_ref().into()),
                    Event::Text(")".into()),
                    Event::End(TagEnd::Paragraph),
                    Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(
                        "json".into(),
                    ))),
                    // Can't panic because a `Value` always serializes
                    Event::Text(
                        serde_json::to_string_pretty(&self.input)
                            .unwrap()
                            .into(),
                    ),
                    Event::End(TagEnd::CodeBlock),
                ]
                .into_iter(),
            )
        } else if options.tool_use {
            Box::new(
                [
                    Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(
                        "json".into(),
                    ))),
                    // Can't panic because derived Serialize, with string keys
                    Event::Text(
                        serde_json::to_string_pretty(self).unwrap().into(),
                    ),
                    Event::End(TagEnd::CodeBlock),
                ]
                .into_iter(),
            )
        } else {
            Box::new(std::iter::empty())
        }
    }
}

#[cfg(feature = "markdown")]
impl std::fmt::Display for Use {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        use crate::markdown::ToMarkdown;

        self.write_markdown(f)
    }
}

/// Result of [`CustomMethodDef`] [`Use`] sent back to the [`Assistant`] as a [`User`]
/// [`Message`].
///
/// # Async calls
///
/// A slow call can be answered right away with [`running`](Self::running), and
/// again under the same [`tool_use_id`](Self::tool_use_id) in later user
/// messages: more `running` ones as it progresses, then one that ends it
/// ([`new`](Self::new), [`completed`](Self::completed) or
/// [`failed`](Self::failed)). The prompt must declare [`Wait`], and the model
/// must support [async tools] (see [`Capabilities::async_tools`]).
///
/// **You own the loop**: running the work, tracking which calls still run,
/// answering the model's [`Wait`] calls and every timeout. Neither the API nor
/// this crate keeps any of it: [`Chat`] seats a running result as it would any
/// other, and sends no later one. See Anthropic's guides to [making tool calls
/// async] and [managing them].
///
/// ```
/// use misanthropic::{Prompt, prompt::message::Role, tool::{self, Wait}};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let call = tool::Use::new("run_tests", Default::default()).with_id("toolu_1");
/// # let id = call.id.clone();
/// let prompt = Prompt::user("Run the tests.")
///     .add_tool(Wait::default().max_wait_seconds(600))
///     .add_message((Role::Assistant, call))?
///     .add_message(tool::Result::running(id.clone(), "Started job 12."))?
///     .add_message((Role::Assistant, "The tests are running."))?
///     // ...and when they finish:
///     .add_message(tool::Result::new(id, "Job 12: 228 passed."))?;
/// # Ok(())
/// # }
/// ```
///
/// [`Assistant`]: crate::prompt::message::Role::Assistant
/// [`User`]: crate::prompt::message::Role::User
/// [`Message`]: crate::prompt::message::Message
/// [`Chat`]: <https://docs.rs/misanthropic/latest/misanthropic/chat/struct.Chat.html>
/// [`Capabilities::async_tools`]: crate::model::Capabilities::async_tools
/// [async tools]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tools>
/// [making tool calls async]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/make-tool-calls-async>
/// [managing them]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/manage-async-tool-calls>
#[derive(Clone, Debug, Deserialize, Hash, derive_more::Display)]
#[serde(try_from = "ResultRepr<'static>")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
// FIXME: On the one hand this can clash with the `Result` type from the
// standard library, but on the other hand it's what the API uses. We should
// probably rename this to avoid confusion, since it is confusing.
#[display("{}", self.content)]
#[non_exhaustive]
pub struct Result {
    /// Unique Id for this tool call.
    pub tool_use_id: Cow<'static, str>,
    /// Output of the tool. If this is an error message it should be written
    /// with the [`Assistant`](crate::prompt::message::Role::Assistant)'s
    /// perspective in mind. It should tell the
    /// [`Assistant`](crate::prompt::message::Role::Assistant) what went wrong
    /// and how they can try to fix it.
    pub content: Content,
    /// The [`Use::toolset_name`] of the call this answers. The API refuses a
    /// result that doesn't match its call; [`Use::result`] copies it.
    pub toolset_name: Option<Cow<'static, str>>,
    /// Use prompt caching. See [`Prompt::cache`] for more information.
    ///
    /// [`Prompt::cache`]: crate::prompt::Prompt::cache
    pub cache_control: Option<crate::prompt::message::CacheControl>,
    /// Private, so the two wire fields it stands for are read by method and
    /// set by constructor.
    outcome: Outcome,
}

/// How a call stands: the wire's `is_error` or its `status`. The API refuses a
/// [`Result`] with both, so this holds one.
#[derive(Clone, Debug, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
enum Outcome {
    /// `is_error`, sent even when `false`: dropping it would change the bytes
    /// of conversations already cached.
    IsError(bool),
    /// `status`.
    Status(Status),
}

/// How the call a [`Result`] answers stands: its [`status`](Result::status).
/// See the [values of `status`].
///
/// [values of `status`]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/make-tool-calls-async#the-values-of-status>
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ToolResultStatus"))]
#[non_exhaustive]
pub enum Status {
    /// The call still runs and accepts more results. See [`Result::running`].
    Running,
    /// The call has ended. A [`Result`] with no status, and not an
    /// [error](Result::error), means the same.
    Completed,
    /// The call has ended with an error. Means the same as
    /// [`Result::error`].
    Failed,
    /// A status this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// The wire shape of a [`Result`], borrowed to serialize one.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
struct ResultRepr<'a> {
    /// Unique Id for this tool call.
    tool_use_id: Cow<'a, str>,
    /// Output of the tool. Absent means there is none.
    #[serde(default = "no_output")]
    content: Cow<'a, Content>,
    /// Is the result an error message? Absent means `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    is_error: Option<bool>,
    /// How the call stands. Not beside `is_error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<Cow<'a, Status>>,
    /// The client toolset the call was to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    toolset_name: Option<Cow<'a, str>>,
    /// Use prompt caching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_control: Option<Cow<'a, crate::prompt::message::CacheControl>>,
}

fn no_output<'a>() -> Cow<'a, Content> {
    Cow::Owned(Content(Vec::new()))
}

impl Serialize for Result {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let (is_error, status) = match &self.outcome {
            Outcome::IsError(is_error) => (Some(*is_error), None),
            Outcome::Status(status) => (None, Some(Cow::Borrowed(status))),
        };
        ResultRepr {
            tool_use_id: Cow::Borrowed(&self.tool_use_id),
            content: Cow::Borrowed(&self.content),
            is_error,
            status,
            toolset_name: self.toolset_name.as_deref().map(Cow::Borrowed),
            cache_control: self.cache_control.as_ref().map(Cow::Borrowed),
        }
        .serialize(serializer)
    }
}

impl TryFrom<ResultRepr<'static>> for Result {
    type Error = &'static str;

    fn try_from(
        repr: ResultRepr<'static>,
    ) -> std::result::Result<Self, Self::Error> {
        let outcome = match (repr.is_error, repr.status) {
            // The API's own words.
            (Some(_), Some(_)) => {
                return Err("`status` and `is_error` cannot be sent together");
            }
            (None, Some(status)) => Outcome::Status(status.into_owned()),
            (is_error, None) => Outcome::IsError(is_error.unwrap_or_default()),
        };
        Ok(Self {
            tool_use_id: repr.tool_use_id,
            content: repr.content.into_owned(),
            toolset_name: repr.toolset_name,
            cache_control: repr.cache_control.map(Cow::into_owned),
            outcome,
        })
    }
}

#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for Result {
    fn schema_name() -> Cow<'static, str> {
        "ToolResult".into()
    }

    fn schema_id() -> Cow<'static, str> {
        concat!(module_path!(), "::Result").into()
    }

    fn json_schema(
        generator: &mut schemars::SchemaGenerator,
    ) -> schemars::Schema {
        let mut schema = ResultRepr::json_schema(generator);
        let both = schemars::json_schema!({
            "required": ["is_error", "status"]
        });
        schema.insert("not".into(), both.to_value());
        schema
    }
}

impl Result {
    /// Answer the call with [`tool_use_id`](Self::tool_use_id) `id`, returning
    /// `content`. A success by default ([`is_error`](Self::is_error) is
    /// `false`); chain [`error`](Self::error) to mark it a failure.
    ///
    /// It ends the call. To answer now and send the output later, use
    /// [`running`](Self::running).
    ///
    /// `id` comes first to match the wire order (`tool_use_id`, then
    /// `content`). With the call at hand, [`Use::result`] is shorter, and
    /// needed for a toolset's. To set a cache breakpoint, convert into a
    /// [`Block`](crate::prompt::message::Block) / [`Content`] / `Message` and
    /// use their `cache()` helpers — [`cache_control`](Self::cache_control) is
    /// deliberately not exposed on this builder.
    pub fn new(
        id: impl Into<Cow<'static, str>>,
        content: impl Into<Content>,
    ) -> Self {
        Self {
            tool_use_id: id.into(),
            content: content.into(),
            toolset_name: None,
            cache_control: None,
            outcome: Outcome::IsError(false),
        }
    }

    /// Say that call `id` is [still running](Status::Running): its first
    /// answer, which makes the call [async](Self#async-calls), or a later
    /// [progress update] with the output since the last one.
    ///
    /// Say in `content` that the work still runs and what identifies it (`Job
    /// 12: 120 of 228 tests done so far`); keep the first one short. Only a
    /// direct call to a custom tool can be async, and the prompt must declare
    /// [`Wait`]. So there is no [`Use::result`] for it: a [client toolset]'s
    /// call is never async, and [turn order] refuses it.
    ///
    /// [client toolset]: Use::toolset_name
    /// [turn order]: crate::prompt::TurnOrderError::RunningToolsetCall
    /// [progress update]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/manage-async-tool-calls#send-progress-updates>
    pub fn running(
        id: impl Into<Cow<'static, str>>,
        content: impl Into<Content>,
    ) -> Self {
        Self::new(id, content).with_status(Status::Running)
    }

    /// End call `id` with [`Status::Completed`], which means the same to the
    /// API as [`new`](Self::new).
    pub fn completed(
        id: impl Into<Cow<'static, str>>,
        content: impl Into<Content>,
    ) -> Self {
        Self::new(id, content).with_status(Status::Completed)
    }

    /// End call `id` with [`Status::Failed`], which means the same to the API
    /// as [`error`](Self::error).
    ///
    /// `reason` is text because the API takes nothing else here. It refuses an
    /// empty one too, so a blank `reason` is sent as `The call failed. No
    /// reason was given.`
    pub fn failed(
        id: impl Into<Cow<'static, str>>,
        reason: impl Into<crate::Text>,
    ) -> Self {
        let reason: crate::Text = reason.into();
        let content = if reason.trim().is_empty() {
            Content::text("The call failed. No reason was given.")
        } else {
            Content::text(reason)
        };
        Self::new(id, content).with_status(Status::Failed)
    }

    /// An error [`Result`] for call `id`, taking its
    /// [`content`](Self::content) from `err`'s [`Display`] and marking
    /// it an [error](Self::error). The shorthand for the common
    /// "a tool call failed, hand the error back to the model" path.
    ///
    /// The error text reaches the
    /// [`Assistant`](crate::prompt::message::Role::Assistant), so prefer
    /// errors whose
    /// `Display` says what went wrong and how to recover.
    ///
    /// [`Display`]: std::fmt::Display
    pub fn from_error(
        id: impl Into<Cow<'static, str>>,
        err: impl std::error::Error,
    ) -> Self {
        Self::new(id, err.to_string()).error()
    }

    /// Mark this result a failure (the wire's `is_error: true`), in place of
    /// any [`status`](Self::status). The
    /// [`content`](Self::content) should be written from the [`Assistant`]'s
    /// perspective: what went wrong and how to fix it.
    ///
    /// [`Assistant`]: crate::prompt::message::Role::Assistant
    #[must_use]
    pub fn error(mut self) -> Self {
        self.outcome = Outcome::IsError(true);
        self
    }

    /// Private: `Failed` needs the content [`failed`](Self::failed) checks.
    fn with_status(mut self, status: Status) -> Self {
        self.outcome = Outcome::Status(status);
        self
    }

    /// The wire's `status`, if this result carries one.
    pub fn status(&self) -> Option<&Status> {
        match &self.outcome {
            Outcome::Status(status) => Some(status),
            Outcome::IsError(_) => None,
        }
    }

    /// Whether the call ended with an error: the wire's `is_error: true`, or
    /// [`Status::Failed`].
    pub fn is_error(&self) -> bool {
        matches!(
            self.outcome,
            Outcome::IsError(true) | Outcome::Status(Status::Failed)
        )
    }

    /// Whether the call [still runs](Status::Running) and accepts more
    /// results. Any other result is final.
    pub fn is_running(&self) -> bool {
        matches!(self.outcome, Outcome::Status(Status::Running))
    }
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for Result {
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};

        if options.tool_results && options.readable_tools {
            // **Tool result** for `id` (an error, or still running), then the
            // content itself, rendered with the same options
            let head = [
                Event::Start(Tag::Paragraph),
                Event::Start(Tag::Strong),
                Event::Text("Tool result".into()),
                Event::End(TagEnd::Strong),
                Event::Text(" for ".into()),
                Event::Code(self.tool_use_id.as_ref().into()),
                Event::Text(
                    if self.is_error() {
                        ", an error"
                    } else if self.is_running() {
                        ", still running"
                    } else {
                        ""
                    }
                    .into(),
                ),
                Event::End(TagEnd::Paragraph),
            ];
            Box::new(
                head.into_iter()
                    .chain(self.content.markdown_events_custom(options)),
            )
        } else if options.tool_results {
            Box::new(
                [
                    Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(
                        "json".into(),
                    ))),
                    // Can't panic because derived Serialize, with string keys
                    Event::Text(
                        serde_json::to_string_pretty(self).unwrap().into(),
                    ),
                    Event::End(TagEnd::CodeBlock),
                ]
                .into_iter(),
            )
        } else {
            Box::new(std::iter::empty())
        }
    }
}

/// A flat `type: object` JSON Schema — the shape [`MethodBuilder`] and the
/// [`CustomMethodDef`] shortcuts emit.
#[derive(Serialize)]
struct ObjectSchema<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    properties: std::collections::BTreeMap<&'a str, Property<'a>>,
    required: Vec<&'a str>,
}

impl Default for ObjectSchema<'_> {
    fn default() -> Self {
        Self {
            kind: "object",
            properties: Default::default(),
            required: Vec::new(),
        }
    }
}

/// One scalar property of an [`ObjectSchema`].
#[derive(Serialize)]
struct Property<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    description: &'a str,
}

impl ObjectSchema<'_> {
    fn into_value(self) -> serde_json::Value {
        // Plain structs of strings: serializing to a `Value` can't fail.
        serde_json::to_value(self).expect("an ObjectSchema is valid JSON")
    }
}

impl Property<'_> {
    fn into_value(self) -> serde_json::Value {
        // As above.
        serde_json::to_value(self).expect("a Property is valid JSON")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_execution_server_tool_wire_shape() {
        // `{"type":"code_execution_20260120","name":"code_execution"}` — the
        // shape sent during the live PTC capture, and the default for good:
        // tools lead the cached prefix.
        let tool = ServerMethodDef::code_execution();
        let json = serde_json::to_value(&tool).unwrap();
        assert_eq!(json["type"], "code_execution_20260120");
        assert_eq!(json["name"], "code_execution");
        assert!(json.get("cache_control").is_none());

        let back: ServerMethodDef = serde_json::from_value(json).unwrap();
        assert!(matches!(back, ServerMethodDef::CodeExecution(_)));
    }

    #[test]
    fn web_search_server_tool_wire_shape() {
        let tool = ServerMethodDef::web_search(
            WebSearch::default()
                .max_uses(5)
                .allowed_domains(["anthropic.com"]),
        );
        let json = serde_json::to_value(&tool).unwrap();
        assert_eq!(json["type"], "web_search_20250305");
        assert_eq!(json["name"], "web_search");
        assert_eq!(json["max_uses"], 5);
        assert_eq!(json["allowed_domains"][0], "anthropic.com");
        // blocked_domains/user_location/cache_control are skipped when None.
        assert!(json.get("blocked_domains").is_none());

        let back: ServerMethodDef = serde_json::from_value(json).unwrap();
        let ServerMethodDef::WebSearch(config) = back else {
            panic!("expected WebSearch");
        };
        assert_eq!(config.max_uses, Some(5));
    }

    #[test]
    fn web_fetch_server_tool_wire_shape() {
        let tool = ServerMethodDef::web_fetch(
            WebFetch::default()
                .max_uses(5)
                .allowed_domains(["docs.rs"])
                .citations(true)
                .max_content_tokens(50_000),
        );
        let json = serde_json::to_value(&tool).unwrap();
        assert_eq!(json["type"], "web_fetch_20250910");
        assert_eq!(json["name"], "web_fetch");
        assert_eq!(json["max_uses"], 5);
        assert_eq!(json["allowed_domains"][0], "docs.rs");
        assert_eq!(json["citations"]["enabled"], true);
        assert_eq!(json["max_content_tokens"], 50_000);
        // blocked_domains/cache_control are skipped when None.
        assert!(json.get("blocked_domains").is_none());

        let back: ServerMethodDef = serde_json::from_value(json).unwrap();
        let ServerMethodDef::WebFetch(config) = back else {
            panic!("expected WebFetch");
        };
        assert_eq!(config.max_uses, Some(5));
        assert_eq!(config.max_content_tokens, Some(50_000));
    }

    #[test]
    fn web_fetch_without_url_sources_omits_it() {
        let tool = ServerMethodDef::web_fetch(WebFetch::default());
        assert_eq!(
            serde_json::to_string(&tool).unwrap(),
            r#"{"type":"web_fetch_20250910","name":"web_fetch"}"#
        );
        // Every key of an empty `UrlSources` is omitted too.
        assert_eq!(
            serde_json::to_string(&UrlSources::default()).unwrap(),
            "{}"
        );
    }

    #[test]
    fn url_sources_docs_examples_round_trip() {
        // The two examples in Anthropic's web fetch docs, as a tool.
        let except = r#"{"type":"web_fetch_20250910","name":"web_fetch","url_sources":{"client_tool_results":{"type":"except","tools":[{"type":"tool_reference","name":"run_code"}]}}}"#;
        let none = r#"{"type":"web_fetch_20250910","name":"web_fetch","url_sources":{"client_tool_results":{"type":"none"}}}"#;

        for (wire, client_tool_results) in [
            (except, ToolResultSource::except(["run_code"])),
            (none, ToolResultSource::None),
        ] {
            let built = ServerMethodDef::web_fetch(
                WebFetch::default().url_sources(
                    UrlSources::default()
                        .client_tool_results(client_tool_results),
                ),
            );
            assert_eq!(serde_json::to_string(&built).unwrap(), wire);
            let parsed: ServerMethodDef = crate::utils::roundtrip(wire);
            assert_eq!(parsed, built);
        }
    }

    #[test]
    fn url_sources_every_shape_round_trips() {
        let wire = r#"{"user_input":{"type":"none"},"client_tool_results":{"type":"only","tools":[{"type":"tool_reference","name":"search_docs"},{"type":"tool_reference","name":"read_inbox"}]},"server_tool_results":{"type":"except","tools":[{"type":"tool_reference","name":"web_search"}]}}"#;
        let built = UrlSources {
            user_input: Some(UserInputSource::None),
            client_tool_results: Some(ToolResultSource::only([
                "search_docs",
                "read_inbox",
            ])),
            server_tool_results: Some(ToolResultSource::except([
                ServerToolName::WebSearch,
            ])),
        };
        assert_eq!(serde_json::to_string(&built).unwrap(), wire);
        assert_eq!(crate::utils::roundtrip::<UrlSources>(wire), built);

        let wire = r#"{"user_input":{"type":"all"},"client_tool_results":{"type":"all"},"server_tool_results":{"type":"only","tools":[{"type":"tool_reference","name":"web_fetch"}]}}"#;
        let built = UrlSources {
            user_input: Some(UserInputSource::All),
            client_tool_results: Some(ToolResultSource::All),
            server_tool_results: Some(ToolResultSource::Only {
                tools: vec![SourceTool::new(ServerToolName::WebFetch)],
            }),
        };
        assert_eq!(serde_json::to_string(&built).unwrap(), wire);
        assert_eq!(crate::utils::roundtrip::<UrlSources>(wire), built);

        let wire = r#"{"server_tool_results":{"type":"none"}}"#;
        assert_eq!(
            crate::utils::roundtrip::<UrlSources>(wire).server_tool_results,
            Some(ToolResultSource::None)
        );
    }

    #[test]
    fn url_sources_rejects_what_the_api_does_not_take() {
        // `user_input` takes no filter.
        for bad in [
            r#"{"user_input":{"type":"only","tools":[]}}"#,
            r#"{"user_input":{"type":"except","tools":[]}}"#,
            // Server tool filters name only web search and web fetch.
            r#"{"server_tool_results":{"type":"only","tools":[{"type":"tool_reference","name":"run_code"}]}}"#,
        ] {
            assert!(
                serde_json::from_str::<UrlSources>(bad).is_err(),
                "accepted {bad}"
            );
        }
    }

    /// Every setter, on the version that takes it. The API accepted each of
    /// these bodies (Haiku 4.5, 2026-12-23).
    #[test]
    fn server_tool_configs_wire_shape() {
        let direct = || [AllowedCaller::direct()];
        for (built, wire) in [
            (
                MethodDef::from(
                    WebSearch::latest()
                        .allowed_domains(["example.com"])
                        .user_location(UserLocation::default().country("US"))
                        .response_inclusion(ResponseInclusion::Full)
                        .allowed_callers(direct())
                        .strict(true),
                ),
                r#"{"type":"web_search_20260318","name":"web_search","allowed_domains":["example.com"],"user_location":{"type":"approximate","country":"US"},"response_inclusion":"full","allowed_callers":["direct"],"strict":true}"#,
            ),
            (
                WebFetch::latest()
                    .citations(true)
                    .max_content_tokens(500)
                    .url_sources(
                        UrlSources::default()
                            .client_tool_results(ToolResultSource::None),
                    )
                    .use_cache(true)
                    .response_inclusion(ResponseInclusion::Full)
                    .allowed_callers(direct())
                    .strict(true)
                    .into(),
                r#"{"type":"web_fetch_20260318","name":"web_fetch","citations":{"enabled":true},"max_content_tokens":500,"url_sources":{"client_tool_results":{"type":"none"}},"use_cache":true,"response_inclusion":"full","allowed_callers":["direct"],"strict":true}"#,
            ),
            (
                CodeExecution::latest()
                    .allowed_callers(direct())
                    .strict(true)
                    .into(),
                r#"{"type":"code_execution_20260521","name":"code_execution","allowed_callers":["direct"],"strict":true}"#,
            ),
            (
                WebSearch::default().defer_loading(true).into(),
                r#"{"type":"web_search_20250305","name":"web_search","defer_loading":true}"#,
            ),
            (
                ToolSearch::regex().cache().into(),
                r#"{"type":"tool_search_tool_regex_20251119","name":"tool_search_tool_regex","cache_control":{"type":"ephemeral"}}"#,
            ),
            (
                ToolSearch::bm25().into(),
                r#"{"type":"tool_search_tool_bm25_20251119","name":"tool_search_tool_bm25"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&built).unwrap(), wire);
            assert_eq!(crate::utils::roundtrip::<MethodDef>(wire), built);
        }
    }

    /// The client tools' defaults, and `latest`, are the bytes they were
    /// before the configs carried a version, so a cached prefix survives.
    #[cfg(all(feature = "memory", feature = "text-editor", feature = "bash"))]
    #[test]
    fn client_tool_defaults_are_unchanged() {
        let cases: [(MethodDef, MethodDef, MethodDef, &str); 3] = [
            (
                Memory::default().into(),
                Memory::latest().into(),
                ServerMethodDef::memory().into(),
                r#"{"type":"memory_20250818","name":"memory"}"#,
            ),
            (
                TextEditor::default().into(),
                TextEditor::latest().into(),
                ServerMethodDef::text_editor().into(),
                r#"{"type":"text_editor_20250728","name":"str_replace_based_edit_tool"}"#,
            ),
            (
                Bash::default().into(),
                Bash::latest().into(),
                ServerMethodDef::bash().into(),
                r#"{"type":"bash_20250124","name":"bash"}"#,
            ),
        ];
        for (default, latest, shorthand, wire) in cases {
            for def in [default, latest, shorthand] {
                assert_eq!(serde_json::to_string(&def).unwrap(), wire);
                assert_eq!(crate::utils::roundtrip::<MethodDef>(wire), def);
            }
        }
        let editor: MethodDef =
            TextEditor::default().max_characters(9).cache().into();
        assert_eq!(
            serde_json::to_string(&editor).unwrap(),
            r#"{"type":"text_editor_20250728","name":"str_replace_based_edit_tool","max_characters":9,"cache_control":{"type":"ephemeral"}}"#,
        );
    }

    /// Every parameter, as Haiku 4.5 accepted each of them (2026-12-23).
    #[cfg(all(feature = "memory", feature = "text-editor", feature = "bash"))]
    #[test]
    fn client_tool_parameters_round_trip() {
        let direct = || [AllowedCaller::direct()];
        let cases: [(MethodDef, &str); 3] = [
            (
                Memory::latest()
                    .input_examples([memory::Known::View {
                        path: "/memories".into(),
                        view_range: None,
                    }])
                    .allowed_callers(direct())
                    .defer_loading(false)
                    .strict(true)
                    .cache()
                    .into(),
                r#"{"type":"memory_20250818","name":"memory","input_examples":[{"command":"view","path":"/memories"}],"allowed_callers":["direct"],"defer_loading":false,"strict":true,"cache_control":{"type":"ephemeral"}}"#,
            ),
            (
                TextEditor::latest()
                    .max_characters(100)
                    .input_examples([text_editor::Known::View {
                        path: "a.txt".into(),
                        view_range: Some([1, -1]),
                    }])
                    .allowed_callers(direct())
                    .defer_loading(false)
                    .strict(true)
                    .into(),
                r#"{"type":"text_editor_20250728","name":"str_replace_based_edit_tool","max_characters":100,"input_examples":[{"command":"view","path":"a.txt","view_range":[1,-1]}],"allowed_callers":["direct"],"defer_loading":false,"strict":true}"#,
            ),
            (
                Bash::latest()
                    .input_examples([bash::Known::Run {
                        command: "ls".into(),
                        background: None,
                        timeout_secs: None,
                    }])
                    .allowed_callers(direct())
                    .defer_loading(false)
                    .strict(true)
                    .into(),
                r#"{"type":"bash_20250124","name":"bash","input_examples":[{"command":"ls"}],"allowed_callers":["direct"],"defer_loading":false,"strict":true}"#,
            ),
        ];
        for (built, wire) in cases {
            assert_eq!(serde_json::to_string(&built).unwrap(), wire);
            assert_eq!(crate::utils::roundtrip::<MethodDef>(wire), built);
        }
    }

    /// A version the crate doesn't know round-trips, and neither it nor a
    /// known one claims another tool that shares the prefix.
    #[cfg(all(feature = "memory", feature = "text-editor", feature = "bash"))]
    #[test]
    fn client_tool_versions_round_trip() {
        for (ty, name) in [
            ("memory_20990101", "memory"),
            ("text_editor_20990101", "str_replace_based_edit_tool"),
            ("bash_20990101", "bash"),
        ] {
            let def: ServerMethodDef = crate::utils::roundtrip(&format!(
                r#"{{"type":"{ty}","name":"{name}"}}"#
            ));
            assert_eq!(def.name(), name);
        }
        for bad in [
            r#"{"type":"bash_code_execution_20250825","name":"bash_code_execution"}"#,
            r#"{"type":"text_editor_20250124","name":"str_replace_editor"}"#,
            r#"{"type":"memory_20250818","name":"bash"}"#,
        ] {
            assert!(serde_json::from_str::<MethodDef>(bad).is_err(), "{bad}");
        }

        let future = Bash::default().version("bash_20990101");
        assert!(matches!(future.version, BashVersion::Other(_)));
        assert!(future.version > Bash::latest().version);
        assert_eq!(Bash::default().version("bash_20250124"), Bash::latest());

        assert_eq!(
            Some(&Memory::latest().version),
            MemoryVersion::KNOWN.last()
        );
        assert_eq!(
            Some(&TextEditor::latest().version),
            TextEditorVersion::KNOWN.last()
        );
        assert_eq!(Some(&Bash::latest().version), BashVersion::KNOWN.last());
        for version in MemoryVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
        for version in TextEditorVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
        for version in BashVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
    }

    /// Each version keeps its `type`, one the crate doesn't know included,
    /// and none takes another tool's.
    #[test]
    fn server_tool_versions_round_trip() {
        for (ty, name) in [
            ("web_search_20250305", "web_search"),
            ("web_search_20260209", "web_search"),
            ("web_search_20260318", "web_search"),
            ("web_fetch_20250910", "web_fetch"),
            ("web_fetch_20260209", "web_fetch"),
            ("web_fetch_20260309", "web_fetch"),
            ("web_fetch_20260318", "web_fetch"),
            ("code_execution_20250825", "code_execution"),
            ("code_execution_20260120", "code_execution"),
            ("code_execution_20260521", "code_execution"),
            ("web_search_20990101", "web_search"),
            ("web_fetch_20990101", "web_fetch"),
            ("code_execution_20990101", "code_execution"),
        ] {
            let def: ServerMethodDef = crate::utils::roundtrip(&format!(
                r#"{{"type":"{ty}","name":"{name}"}}"#
            ));
            assert_eq!(def.name(), name);
        }
        for bad in [
            r#"{"type":"computer_20990101","name":"web_search"}"#,
            r#"{"type":"web_search_20990101","name":"web_fetch"}"#,
            r#"{"name":"web_search"}"#,
        ] {
            assert!(serde_json::from_str::<MethodDef>(bad).is_err(), "{bad}");
        }
        assert!(WebSearchVersion::V20260318 > WebSearchVersion::default());
        assert_eq!(WebFetch::latest().version, WebFetchVersion::V20260318);

        // `latest` is the last of the known, a string names either kind, and
        // the names the derive writes are the ones `name` gives.
        assert_eq!(
            Some(&CodeExecution::latest().version),
            CodeExecutionVersion::KNOWN.last()
        );
        assert_eq!(
            WebSearch::default().version("web_search_20260318"),
            WebSearch::latest()
        );
        let future = WebSearch::default().version("web_search_20990101");
        assert!(matches!(future.version, WebSearchVersion::Other(_)));
        assert!(future.version > WebSearch::latest().version);
        for version in WebSearchVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
        for version in WebFetchVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
        for version in CodeExecutionVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
    }

    #[test]
    fn allowed_callers_empty_clears() {
        let search = WebSearch::latest()
            .allowed_callers([AllowedCaller::code_execution_20260521()]);
        assert_eq!(
            serde_json::to_value(&search).unwrap()["allowed_callers"][0],
            "code_execution_20260521"
        );
        assert!(search.allowed_callers([]).allowed_callers.is_none());
    }

    #[test]
    fn tool_search_variants_wire_shape() {
        for (tool, ty, name) in [
            (
                ServerMethodDef::tool_search_regex(),
                "tool_search_tool_regex_20251119",
                "tool_search_tool_regex",
            ),
            (
                ServerMethodDef::tool_search_bm25(),
                "tool_search_tool_bm25_20251119",
                "tool_search_tool_bm25",
            ),
        ] {
            let json = serde_json::to_value(&tool).unwrap();
            assert_eq!(json["type"], ty);
            assert_eq!(json["name"], name);
            // No config beyond type/name when uncached.
            assert!(json.get("cache_control").is_none());

            // Round-trips back to the same variant.
            let back: ServerMethodDef = serde_json::from_value(json).unwrap();
            assert_eq!(back, tool);
        }
    }

    #[test]
    fn tool_search_is_cacheable() {
        let mut def: MethodDef = ServerMethodDef::tool_search_regex().into();
        assert!(!def.is_cached());
        def.cache_with(crate::prompt::message::CacheControl::ephemeral());
        assert!(def.is_cached());
        // The breakpoint survives serialization.
        let json = serde_json::to_value(&def).unwrap();
        assert!(json.get("cache_control").is_some());
    }

    #[test]
    fn tool_search_name_is_fixed() {
        let bad = serde_json::json!({
            "type": "tool_search_tool_regex_20251119",
            "name": "not_the_right_name",
        });
        assert!(serde_json::from_value::<ServerMethodDef>(bad).is_err());
    }

    #[test]
    fn web_search_name_must_be_web_search() {
        // A wrong `name` is rejected on deserialize.
        let bad = serde_json::json!({
            "type": "web_search_20250305",
            "name": "not_web_search",
        });
        assert!(serde_json::from_value::<ServerMethodDef>(bad).is_err());
    }

    #[test]
    fn tooldef_untagged_discriminates_by_type() {
        // A custom tool (no `type`) round-trips as Custom; a server tool (has a
        // versioned `type`) round-trips as Server.
        let custom: MethodDef =
            CustomMethodDef::simple("ping", "Ping a server.").into();
        let server: MethodDef =
            ServerMethodDef::web_search(WebSearch::default()).into();

        let custom_json = serde_json::to_value(&custom).unwrap();
        assert!(custom_json.get("type").is_none());
        assert!(custom_json.get("input_schema").is_some());
        assert!(matches!(
            serde_json::from_value::<MethodDef>(custom_json).unwrap(),
            MethodDef::Custom(_)
        ));

        let server_json = serde_json::to_value(&server).unwrap();
        assert_eq!(server_json["type"], "web_search_20250305");
        assert!(matches!(
            serde_json::from_value::<MethodDef>(server_json).unwrap(),
            MethodDef::Server(_)
        ));
    }

    #[test]
    fn prompt_mixes_custom_and_server_tools_in_tools_array() {
        let prompt = crate::Prompt::default()
            .add_tool(CustomMethodDef::simple("ping", "Ping a server."))
            .add_tool(ServerMethodDef::web_search(WebSearch::default()));

        let json = serde_json::to_value(&prompt).unwrap();
        let tools = json["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 2);
        // Custom tool: no `type`, has `input_schema`.
        assert!(tools[0].get("type").is_none());
        assert_eq!(tools[0]["name"], "ping");
        // Server tool: versioned `type`.
        assert_eq!(tools[1]["type"], "web_search_20250305");

        // The whole prompt round-trips, preserving both tool kinds.
        let back: crate::Prompt = serde_json::from_value(json).unwrap();
        let methods = back.tools.unwrap();
        assert!(matches!(methods[0], MethodDef::Custom(_)));
        assert!(matches!(methods[1], MethodDef::Server(_)));
    }

    #[test]
    fn test_method_simple() {
        let method =
            CustomMethodDef::simple("test_method", "A simple test method");

        assert_eq!(method.name, "test_method");
        assert_eq!(method.description, "A simple test method");
        assert_eq!(
            method.schema,
            serde_json::json!({
                "type": "object",
                "properties": {},
                "required": []
            })
        );
    }

    #[test]
    fn test_method_with_string_param() {
        let method = CustomMethodDef::with_string_param(
            "get_weather",
            "Get weather for a location",
            "location",
            "The city name",
            true,
        );

        assert_eq!(method.name, "get_weather");
        assert_eq!(method.description, "Get weather for a location");
        assert_eq!(
            method.schema,
            serde_json::json!({
                "type": "object",
                "properties": {
                    "location": {
                        "type": "string",
                        "description": "The city name"
                    }
                },
                "required": ["location"]
            })
        );
    }

    #[test]
    fn test_method_builder_param_helpers() {
        let method = CustomMethodDef::builder("test_method")
            .description("Test method with multiple params")
            .string_param("name", "A person's name", true)
            .boolean_param("active", "Whether the person is active", true)
            .number_param("age", "A person's age", false)
            .build()
            .unwrap();

        assert_eq!(method.name, "test_method");
        assert_eq!(method.description, "Test method with multiple params");

        let expected_schema = serde_json::json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "A person's name"
                },
                "active": {
                    "type": "boolean",
                    "description": "Whether the person is active"
                },
                "age": {
                    "type": "number",
                    "description": "A person's age"
                }
            },
            "required": ["name", "active"]
        });

        assert_eq!(method.schema, expected_schema);
    }

    #[test]
    #[cfg(feature = "schema-order-check")]
    fn build_rejects_required_after_optional() {
        let err = CustomMethodDef::builder("test_method")
            .description("Interleaved params")
            .string_param("name", "A person's name", true)
            .number_param("age", "A person's age", false)
            .boolean_param("active", "Whether the person is active", true)
            .build()
            .unwrap_err();

        let ToolBuildError::InvalidInputSchema { message, .. } = err else {
            panic!("expected InvalidInputSchema, got {err:?}");
        };
        assert!(message.starts_with(
            "required property `active` is declared after optional property \
             `age`."
        ));

        // The unchecked escape hatch still builds the interleaved shape.
        let def = CustomMethodDef::builder("test_method")
            .description("Interleaved params")
            .number_param("age", "A person's age", false)
            .string_param("name", "A person's name", true)
            .build_unchecked();
        assert_eq!(def.schema["required"][0], "name");
    }

    #[test]
    #[cfg(feature = "schema-order-check")]
    fn property_order_check_allows_grouped_and_all_optional() {
        let ok = |required: &[&str]| {
            let properties: serde_json::Map<_, _> = ["a", "b", "c"]
                .into_iter()
                .map(|k| (k.to_string(), serde_json::Value::Null))
                .collect();
            let schema = serde_json::json!({
                "type": "object",
                "properties": properties,
                "required": required,
            });
            MethodBuilder::check_property_order(&schema)
        };
        assert!(ok(&[]).is_ok());
        assert!(ok(&["a", "b", "c"]).is_ok());
        assert!(ok(&["a"]).is_ok());
        assert!(ok(&["a", "b"]).is_ok());
        assert!(ok(&["b"]).is_err());
        assert!(ok(&["a", "c"]).is_err());
    }

    /// `zulu` required, `alpha` optional, `mike` required: interleaved, in an
    /// order alphabetical sorting would scramble. The fixture's one tool.
    fn interleaved_method() -> serde_json::Value {
        let prompt: serde_json::Value = serde_json::from_str(include_str!(
            "../test/data/interleaved_tool.prompt.json"
        ))
        .unwrap();
        prompt["tools"][0].clone()
    }

    #[test]
    fn receive_paths_accept_interleaved_schemas() {
        let wire = interleaved_method();
        let from_value = CustomMethodDef::try_from(wire.clone()).unwrap();
        let from_ser = CustomMethodDef::from_serializable(&wire).unwrap();
        let de: CustomMethodDef = serde_json::from_value(wire.clone()).unwrap();
        for def in [from_value, from_ser, de] {
            assert_eq!(serde_json::to_value(&def).unwrap(), wire);
        }
    }

    #[test]
    fn try_from_checked_types_a_malformed_definition() {
        let err = CustomMethodDef::try_from_checked("not a tool").unwrap_err();
        assert!(matches!(err, ToolBuildError::Json(_)), "{err:?}");
    }

    #[test]
    #[cfg(feature = "schema-order-check")]
    fn authoring_paths_reject_interleaved_schemas() {
        let wire = interleaved_method();

        let err = CustomMethodDef::try_from_checked(&wire).unwrap_err();
        let message = err.to_string();
        assert!(message.starts_with(
            "Invalid input schema because: required property `mike` is \
             declared after optional property `alpha`."
        ));
        assert!(message.ends_with("use `CustomMethodDef::try_from`."));
        assert!(!message.contains("build_unchecked"));

        // A builder is authored, so `TryFrom<MethodBuilder>` (and with it
        // `Prompt::try_add_tool`) checks order like `build`.
        let builder: MethodBuilder = serde_json::from_value(wire).unwrap();
        let err = crate::Prompt::default().try_add_tool(builder).unwrap_err();
        assert!(
            err.to_string()
                .ends_with("use `MethodBuilder::build_unchecked()`.")
        );
    }

    #[test]
    #[cfg(feature = "schema-order-check")]
    #[should_panic(expected = "tool method `Interleaved`: Invalid input \
                               schema because: required property `title` is \
                               declared after optional property `note`. \
                               Declare every required property before any \
                               optional one (or disable the \
                               `schema-order-check` feature): it's the one \
                               layout every engine generates in the same \
                               order, and field order changes what the model \
                               generates.")]
    fn tool_args_definition_panics_on_required_after_optional() {
        use crate::tool::ToolArgs;

        #[derive(serde::Deserialize, schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Interleaved {
            note: Option<String>,
            title: String,
        }
        impl ToolArgs for Interleaved {
            const NAME: &'static str = "Interleaved";
            const DESCRIPTION: &'static str = "Out of order.";
        }

        let _ = Interleaved::definition();
    }

    #[test]
    fn test_method_builder_param_helpers_with_existing_schema() {
        // Start with an existing schema and add to it
        let method = CustomMethodDef::builder("test_method")
            .description("Test method")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "existing": {
                        "type": "string",
                        "description": "An existing property"
                    }
                },
                "required": ["existing"]
            }))
            .string_param("new_param", "A new parameter", true)
            .build()
            .unwrap();

        let properties = method.schema["properties"].as_object().unwrap();
        assert!(properties.contains_key("existing"));
        assert!(properties.contains_key("new_param"));

        let required = method.schema["required"].as_array().unwrap();
        assert!(
            required
                .contains(&serde_json::Value::String("existing".to_string()))
        );
        assert!(
            required
                .contains(&serde_json::Value::String("new_param".to_string()))
        );
    }

    #[test]
    fn use_try_from_value() {
        let value = serde_json::json!({
            "id": "test_id",
            "name": "test_name",
            "input": {
                "test_key": "test_value"
            }
        });

        let use_ = Use::try_from(value).unwrap();

        assert_eq!(use_.id, "test_id");
        assert_eq!(use_.name, "test_name");
        assert_eq!(
            use_.input,
            serde_json::json!({
                "test_key": "test_value"
            })
        );
    }

    #[test]
    #[cfg(feature = "markdown")]
    fn test_use_markdown() {
        use crate::markdown::ToMarkdown;

        let use_ = Use::new(
            "test_name",
            serde_json::json!({
                "test_key": "test_value"
            }),
        )
        .with_id("test_id");

        let markdown = use_.markdown_verbose().unwrap();

        assert_eq!(
            markdown.as_ref(),
            "\n````json\n{\n  \"id\": \"test_id\",\n  \"name\": \"test_name\",\n  \"input\": {\n    \"test_key\": \"test_value\"\n  }\n}\n````"
        );

        // By default the tool use is not included in the markdown, however this
        // might change in the future. Really, our Display impl could just
        // return an empty &str but this is more consistent with the rest of the
        // crate.
        assert_eq!(use_.to_string(), "");
    }

    #[test]
    fn test_tool_schema_validation() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "letter": {
                    "type": "string",
                    "description": "The letter to count",
                },
                "string": {
                    "type": "string",
                    "description": "The string to count letters in",
                },
            },
            "required": ["letter", "string"],
        });

        assert!(MethodBuilder::is_valid_input_schema(&schema).is_ok());

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "letter": {
                    "type": "string",
                    "description": "The letter to count",
                },
                "string": {
                    "type": "string",
                    "description": "The string to count letters in",
                },
            },
            "required": "letter",
        });

        assert!(MethodBuilder::is_valid_input_schema(&schema).is_err());
    }

    #[test]
    fn test_build() {
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": ["letter", "string"],
            }))
            .build()
            .unwrap();

        assert_eq!(tool.name, "test_name");
        assert_eq!(tool.description, "test_description");
        assert_eq!(
            tool.schema,
            serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": ["letter", "string"],
            })
        );

        // Test error cases
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": "letter",
            }))
            .build();

        assert!(matches!(
            tool,
            Err(ToolBuildError::InvalidInputSchema { .. })
        ));

        // input schema not an object
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .schema(serde_json::Value::String("blah".into()))
            .build();

        assert!(matches!(
            tool,
            Err(ToolBuildError::InvalidInputSchema { .. })
        ));

        // Properties not an object
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .schema(serde_json::json!({
                "type": "object",
                "properties": "blah",
                "required": ["letter", "string"],
            }))
            .build();

        assert!(matches!(
            tool,
            Err(ToolBuildError::InvalidInputSchema { .. })
        ));

        // `required` lists keys absent from (here, missing) `properties`
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .schema(serde_json::json!({
                "type": "object",
                "required": ["letter", "string"],
            }))
            .build();

        assert!(matches!(
            tool,
            Err(ToolBuildError::InvalidInputSchema { .. })
        ));

        // No `required` array is valid (all-optional / no-arg methods). It is
        // optional per JSON Schema and treated as empty when absent.
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
            }))
            .build();

        assert!(tool.is_ok());

        // required keys not found in properties
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": ["letter", "string", "foo"],
            }))
            .build();

        assert!(matches!(
            tool,
            Err(ToolBuildError::InvalidInputSchema { .. })
        ));

        // required keys not strings
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": [1, 2],
            }))
            .build();

        assert!(matches!(
            tool,
            Err(ToolBuildError::InvalidInputSchema { .. })
        ));

        // missing schema
        let tool = CustomMethodDef::builder("test_name")
            .description("test_description")
            .build();

        assert!(matches!(tool, Err(ToolBuildError::EmptyInputSchema)));

        // with missing names and descriptions
        let tool = CustomMethodDef::builder("")
            .description("foo")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": ["letter", "string"],
            }))
            .build();

        assert!(matches!(tool, Err(ToolBuildError::EmptyName)));

        let tool = CustomMethodDef::builder("foo")
            .description("")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": ["letter", "string"],
            }))
            .build();

        assert!(matches!(tool, Err(ToolBuildError::EmptyDescription)));
    }

    #[test]
    fn test_choice_serde() {
        for choice in [
            Choice::auto(),
            Choice::any(),
            Choice::method("test_name"),
            Choice::none(),
            Choice::any().disable_parallel_tool_use(),
        ] {
            let json = serde_json::to_string(&choice).unwrap();
            let choice2: Choice = serde_json::from_str(&json).unwrap();
            assert_eq!(choice, choice2);
        }

        // `disable_parallel_tool_use` is omitted when false.
        assert_eq!(
            serde_json::to_value(Choice::auto()).unwrap(),
            serde_json::json!({ "type": "auto" })
        );
        assert_eq!(
            serde_json::to_value(Choice::none()).unwrap(),
            serde_json::json!({ "type": "none" })
        );
        assert_eq!(
            serde_json::to_value(
                Choice::method("t").disable_parallel_tool_use()
            )
            .unwrap(),
            serde_json::json!({
                "type": "tool",
                "name": "t",
                "disable_parallel_tool_use": true,
            })
        );
    }

    #[test]
    fn eager_input_streaming_round_trips() {
        let method = CustomMethodDef::builder("a")
            .description("b")
            .schema(serde_json::json!({
                "type": "object", "properties": {}
            }))
            .eager_input_streaming(true)
            .build()
            .unwrap();
        let json = serde_json::to_value(&method).unwrap();
        assert_eq!(json["eager_input_streaming"], true);
        let back: CustomMethodDef = serde_json::from_value(json).unwrap();
        assert_eq!(back, method);
    }

    /// Both accepted live (Haiku 4.5, 2026-12-23), by `tools` that this used
    /// to change or refuse.
    #[test]
    fn a_received_definition_keeps_its_examples_and_may_lack_a_description() {
        let request: serde_json::Value = serde_json::from_str(include_str!(
            "../test/data/requests/input_examples.json"
        ))
        .unwrap();
        let wire = &request["tools"][0];
        let def: MethodDef = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&def).unwrap(), *wire);
        let examples = def.as_method().unwrap().input_examples.as_ref();
        assert_eq!(examples.unwrap().len(), 2);

        let mut bare = wire.clone();
        bare.as_object_mut().unwrap().remove("description");
        for import in [
            CustomMethodDef::try_from(bare.clone()).unwrap(),
            serde_json::from_value(bare.clone()).unwrap(),
        ] {
            assert_eq!(import.description, "");
            assert_eq!(serde_json::to_value(import).unwrap(), bare);
        }
        // One of your own still needs it.
        assert!(matches!(
            CustomMethodDef::try_from_checked(bare),
            Err(ToolBuildError::EmptyDescription)
        ));
    }

    /// The API takes these for the latest dated version (Haiku 4.5,
    /// 2026-12-23). They stay as they came: the `type` is part of the cached
    /// prefix.
    #[test]
    fn undated_tool_search_stays_undated() {
        for (name, undated) in [
            (
                "tool_search_tool_regex",
                ServerMethodDef::ToolSearchRegexLatest(ToolSearch::regex()),
            ),
            (
                "tool_search_tool_bm25",
                ServerMethodDef::ToolSearchBm25Latest(ToolSearch::bm25()),
            ),
        ] {
            let mut def: MethodDef = crate::utils::roundtrip(&format!(
                r#"{{"type":"{name}","name":"{name}"}}"#
            ));
            assert_eq!(def, MethodDef::Server(undated));
            assert_eq!(def.name(), name);
            def.cache_with(crate::prompt::message::CacheControl::one_hour());
            assert!(def.is_cached());
            assert_eq!(serde_json::to_value(&def).unwrap()["type"], name);
        }
        // Ours are still the dated ones.
        let ours: MethodDef = ToolSearch::regex().into();
        assert_eq!(ours, ServerMethodDef::tool_search_regex().into());
    }

    #[test]
    fn test_defer_loading_serde() {
        let mut method = CustomMethodDef::simple("ping", "Ping a server.");
        // Omitted when unset.
        assert!(
            serde_json::to_value(&method)
                .unwrap()
                .get("defer_loading")
                .is_none()
        );

        method.defer_loading = Some(true);
        let json = serde_json::to_value(&method).unwrap();
        assert_eq!(json["defer_loading"], true);

        // Round-trips through the builder-based `Deserialize`.
        let back: CustomMethodDef = serde_json::from_value(json).unwrap();
        assert_eq!(back.defer_loading, Some(true));
    }

    #[test]
    fn allowed_caller_serializes_to_bare_string() {
        // Known kinds are their bare wire token; an unknown one round-trips
        // verbatim through `Other`.
        assert_eq!(
            serde_json::to_value(AllowedCaller::code_execution_20260120())
                .unwrap(),
            serde_json::json!("code_execution_20260120")
        );
        assert_eq!(
            serde_json::to_value(AllowedCaller::direct()).unwrap(),
            serde_json::json!("direct")
        );
        let future = serde_json::json!("code_execution_29991231");
        let parsed: AllowedCaller =
            serde_json::from_value(future.clone()).unwrap();
        assert!(matches!(parsed, AllowedCaller::Other(_)));
        assert_eq!(serde_json::to_value(&parsed).unwrap(), future);
    }

    #[test]
    fn allowed_callers_builder_and_serde() {
        // `.programmatic()` is sugar for the code-execution caller.
        let method = CustomMethodDef::builder("query_sales")
            .description("Query sales.")
            .schema(serde_json::json!({"type": "object"}))
            .programmatic()
            .build()
            .unwrap();
        assert_eq!(
            method.allowed_callers,
            Some(vec![AllowedCaller::code_execution_20260120()])
        );
        let json = serde_json::to_value(&method).unwrap();
        assert_eq!(
            json["allowed_callers"],
            serde_json::json!(["code_execution_20260120"])
        );

        // Round-trips through the builder-based `Deserialize`.
        let back: CustomMethodDef = serde_json::from_value(json).unwrap();
        assert_eq!(back.allowed_callers, method.allowed_callers);

        // Omitted when unset; an empty list clears back to the default.
        let bare = CustomMethodDef::simple("ping", "Ping.");
        assert!(
            serde_json::to_value(&bare)
                .unwrap()
                .get("allowed_callers")
                .is_none()
        );
        let cleared = CustomMethodDef::builder("ping")
            .description("Ping.")
            .schema(serde_json::json!({"type": "object"}))
            .allowed_callers([])
            .build()
            .unwrap();
        assert_eq!(cleared.allowed_callers, None);
    }

    #[test]
    fn test_result_serde() {
        let result = Result::new("test_id", "test_content");

        let json = serde_json::to_string(&result).unwrap();
        let result2: Result = serde_json::from_str(&json).unwrap();
        assert_eq!(result, result2);
    }

    #[test]
    fn test_result_construction() {
        let result = Result::new("test_id", "test_content");

        assert_eq!(result.tool_use_id, "test_id");
        assert_eq!(result.content.to_string(), "test_content");
        assert!(!result.is_error());

        // `from_error` lifts any `std::error::Error` into an error result.
        let err = "boom".parse::<u32>().unwrap_err();
        let result = Result::from_error("test_id", err);
        assert!(result.is_error());
        assert_eq!(result.tool_use_id, "test_id");
    }

    /// The API answers a toolset's result without its name with a 400, and
    /// nothing but this says that it is written: see `ResultRepr`.
    #[test]
    fn a_toolset_result_keeps_its_name() {
        let call = Use::new("left_click", serde_json::json!({}))
            .with_id("toolu_1")
            .with_toolset_name("computer");
        for (result, how) in [
            (call.result("OK"), r#""is_error":false"#),
            (call.result("No.").error(), r#""is_error":true"#),
            (call.not_executed(), r#""is_error":true"#),
            (call.failed("No."), r#""status":"failed""#),
        ] {
            let json = serde_json::to_string(&result).unwrap();
            let named = format!(r#"{how},"toolset_name":"computer""#);
            assert!(json.contains(&named), "{json}");
            let back: Result = serde_json::from_str(&json).unwrap();
            assert_eq!(back, result);
            assert_eq!(back.toolset_name.as_deref(), Some("computer"));
        }
        // Without one the bytes are as they were.
        let plain = Use::new("a", serde_json::json!({})).with_id("toolu_1");
        assert!(!plain.failed("").content.is_empty());
        let json = serde_json::to_string(&plain.result("OK")).unwrap();
        assert!(!json.contains("toolset_name"), "{json}");
    }

    #[test]
    fn test_tool_from_serializable() {
        let tool = CustomMethodDef::from_serializable(serde_json::json!({
            "name": "test_name",
            "description": "test_description",
            "input_schema": {
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": ["letter", "string"],
            },
        }))
        .unwrap();

        assert_eq!(tool.name, "test_name");
        assert_eq!(tool.description, "test_description");
        assert_eq!(
            tool.schema,
            serde_json::json!({
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                "required": ["letter", "string"],
            })
        );

        // Test invalid schema. Comprehensive testing of this is in the builder
        // tests. This just makes sure that the error is propagated.
        let tool = CustomMethodDef::from_serializable(serde_json::json!({
            "name": "test_name",
            "description": "test_description",
            "input_schema": {
                "type": "object",
                "properties": {
                    "letter": {
                        "type": "string",
                        "description": "The letter to count",
                    },
                    "string": {
                        "type": "string",
                        "description": "The string to count letters in",
                    },
                },
                // should be an array
                "required": "letter",
            },
        }));

        assert!(tool.is_err());
    }

    #[test]
    fn test_method_strict_defaults_none_and_elides() {
        let tool = CustomMethodDef::simple("ping", "Ping a server.");
        assert_eq!(tool.strict, None);
        assert!(!tool.is_strict());

        let wire = serde_json::to_value(&tool).unwrap();
        assert!(
            wire.as_object().unwrap().get("strict").is_none(),
            "strict must be elided when None, got {wire:#}",
        );
    }

    #[test]
    fn test_method_builder_strict_flag() {
        let tool = CustomMethodDef::builder("ping")
            .description("Ping a server.")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "host": { "type": "string", "description": "hostname" }
                },
                "required": ["host"],
            }))
            .strict(true)
            .build()
            .unwrap();

        assert_eq!(tool.strict, Some(true));
        assert!(tool.is_strict());
        let wire = serde_json::to_value(&tool).unwrap();
        assert_eq!(wire["strict"], serde_json::Value::Bool(true));
    }

    #[test]
    fn test_method_strict_mut_setter() {
        let mut tool = CustomMethodDef::simple("ping", "Ping a server.");
        tool.strict(true);
        assert_eq!(tool.strict, Some(true));
    }

    #[test]
    fn test_method_strict_roundtrips_through_deserialize() {
        let wire = serde_json::json!({
            "name": "ping",
            "description": "Ping a server.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "host": { "type": "string", "description": "hostname" }
                },
                "required": ["host"],
            },
            "strict": true,
        });
        let tool = CustomMethodDef::from_serializable(wire).unwrap();
        assert_eq!(tool.strict, Some(true));
    }

    #[test]
    fn test_method_builder_preserves_strict() {
        let tool = CustomMethodDef::builder("ping")
            .description("Ping a server.")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "host": { "type": "string", "description": "hostname" }
                },
                "required": ["host"],
            }))
            .strict(true)
            .build()
            .unwrap();
        assert_eq!(tool.strict, Some(true));
    }

    #[test]
    fn test_caller_tool_id() {
        assert_eq!(Caller::direct().tool_id(), None);
        assert_eq!(
            Caller::code_execution_20260120("srvtoolu_1").tool_id(),
            Some("srvtoolu_1")
        );
        assert_eq!(
            Caller::code_execution_20250825("srvtoolu_2").tool_id(),
            Some("srvtoolu_2")
        );
        // An unmodeled caller is read from its raw shape.
        let future: Caller = serde_json::from_str(
            r#"{"type": "code_execution_29990101", "tool_id": "srvtoolu_3"}"#,
        )
        .unwrap();
        assert!(matches!(future, Caller::Other(_)));
        assert_eq!(future.tool_id(), Some("srvtoolu_3"));
    }

    /// A schema of the caller's own needn't have `properties` or `required`
    /// for a parameter to be added to it.
    #[test]
    fn params_are_added_to_a_schema_without_the_keys() {
        use serde_json::json;

        for schema in [
            json!({"type": "object"}),
            json!({"type": "object", "properties": {}}),
            json!({"type": "object", "required": []}),
        ] {
            let tool = CustomMethodDef::builder("a")
                .description("A")
                .schema(schema)
                .string_param("b", "B", true)
                .string_param("c", "C", false)
                .build()
                .unwrap();
            assert_eq!(
                tool.schema,
                json!({
                    "type": "object",
                    "properties": {
                        "b": {"type": "string", "description": "B"},
                        "c": {"type": "string", "description": "C"},
                    },
                    "required": ["b"],
                })
            );
        }
        // What isn't a schema is still `build`'s to refuse.
        let tool = CustomMethodDef::builder("a")
            .description("A")
            .schema(json!("object"))
            .string_param("b", "B", true);
        assert!(tool.build().is_err());
    }
}
