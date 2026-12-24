//! [Browser use] ([`BrowserToolset`]): the model reads and works web pages in
//! a browser that is yours.
//!
//! Like [computer use], it is a *client-executed* toolset: one definition
//! gives the model most of [`MEMBERS`], and each call is a [`Use`] with a
//! member's [`name`](Use::name) and a [`toolset_name`](Use::toolset_name) of
//! [`TOOLSET`]. A [`Command`] is read from one with [`TryFrom`], and
//! [`Use::result`] answers it, with text, an [`Image`] or a [`BrowserState`].
//!
//! ```
//! use misanthropic::{
//!     prompt::message::{Block, BrowserState, BrowserTab, Content},
//!     tool::{self, Use, browser::{Command, Known}},
//! };
//!
//! /// Run one call. Run a turn's in order, and once one fails answer the
//! /// rest with `call.not_executed()`.
//! fn run(call: &Use) -> tool::Result {
//!     match Command::try_from(call) {
//!         Ok(Command::Known(Known::Navigate { url, .. })) => {
//!             // ... check the url's scheme and host, then load it.
//!             let tab = BrowserTab::new("tab-1", "Example", url.clone());
//!             call.result([
//!                 Block::text(format!("Navigated to {url}")),
//!                 BrowserState::default().tab(tab.active()).into(),
//!             ])
//!         }
//!         // ...
//!         Ok(_) => call.result("Error: not supported.").error(),
//!         Err(e) => call.result(e.to_string()).error(),
//!     }
//! }
//! ```
//!
//! **What a page says is untrusted input**, and can tell the model what to
//! do: read the docs' [security considerations] first.
//!
//! [Browser use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool>
//! [computer use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool>
//! [security considerations]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#security-considerations>
//! [`Image`]: crate::prompt::message::Image

use std::{borrow::Cow, collections::BTreeMap};

use serde::{Deserialize, Serialize};

use super::{
    AllowedCaller, CommandError, MemberConfig, ScrollDirection, Use, toolset,
};
use crate::prompt::message::CacheControl;

pub use crate::prompt::message::{BrowserChange, BrowserState, BrowserTab};

/// The [`Use::toolset_name`] of a [`BrowserToolset`]'s calls.
pub const TOOLSET: &str = "browser";

/// The members of a [`BrowserToolset`], enabled by default but for the
/// [`OPTIONAL_MEMBERS`].
pub const MEMBERS: &[&str] = &[
    "close_tab",
    "double_click",
    "file_upload",
    "find",
    "form_input",
    "get_page_text",
    "hold_key",
    "hover",
    "javascript_exec",
    "key",
    "left_click",
    "left_click_drag",
    "left_mouse_down",
    "left_mouse_up",
    "list_tabs",
    "middle_click",
    "mouse_move",
    "navigate",
    "new_tab",
    "read_console",
    "read_network",
    "read_page",
    "right_click",
    "screenshot",
    "scroll",
    "scroll_to",
    "switch_tab",
    "triple_click",
    "type",
    "wait",
    "zoom",
];

/// The [`MEMBERS`] disabled by default. Each [widens what a page can do] or
/// tell the model.
///
/// [widens what a page can do]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#enable-optional-member-tools>
pub const OPTIONAL_MEMBERS: &[&str] = &[
    "file_upload",
    "javascript_exec",
    "read_console",
    "read_network",
];

/// A version of the [browser use] toolset, sent as [`BrowserToolset`]'s
/// `type`. Later versions compare greater, and a string converts to one.
///
/// [browser use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool>
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum BrowserToolsetVersion {
    /// `browser_toolset_20260801`.
    #[default]
    #[serde(rename = "browser_toolset_20260801")]
    V20260801,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Custom(Cow<'static, str>),
}

/// Configuration for [browser use] ([`ServerMethodDef::BrowserToolset`]): a
/// browser as 27 tools in one definition, and four [more](OPTIONAL_MEMBERS)
/// to [enable](Self::enable). No beta flag. See the [module docs](self) for
/// how to run its calls.
///
/// ```
/// use misanthropic::{Prompt, tool::BrowserToolset};
///
/// let prompt = Prompt::default().add_tool(
///     BrowserToolset::latest()
///         .enable(["read_console"])
///         .disable(["left_mouse_down", "left_mouse_up"]),
/// );
/// ```
///
/// Needs [Claude Opus 4.8, or a Claude 5 model]. The definition is about
/// 6,600 input tokens. A [`Choice::method`](super::Choice::method) can't name
/// it or a member.
///
/// [browser use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool>
/// [Claude Opus 4.8, or a Claude 5 model]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#availability-feature-support>
/// [`ServerMethodDef::BrowserToolset`]: super::ServerMethodDef::BrowserToolset
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserToolset {
    /// The toolset's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: BrowserToolsetVersion,
    /// Settings by member, for those that differ from the default. See
    /// [`Self::enable`], [`Self::disable`] and [`Self::defer_loading`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "BTreeMap<String, MemberConfig>")
    )]
    pub configs: BTreeMap<Cow<'static, str>, MemberConfig>,
    /// Which contexts may call this toolset. The API takes only
    /// [`AllowedCaller::direct`], the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// Set a cache breakpoint on this toolset. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

toolset::toolset_setters!(BrowserToolset, BrowserToolsetVersion);

/// A typed browser command, read from a [`BrowserToolset`]'s call with
/// [`TryFrom`].
///
/// A known/unknown union, like the other client-executed tools' commands. A
/// known member with input it doesn't take is [`Unknown`](Self::Unknown) too,
/// so answer that with an error rather than a panic.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
pub enum Command {
    /// A command with typed support.
    Known(Known),
    /// An unrecognized command, kept verbatim so it round-trips. Handle it
    /// yourself or return an error to the model.
    Unknown {
        /// The member's name.
        name: Cow<'static, str>,
        /// The command's input.
        #[serde(flatten)]
        rest: serde_json::Map<String, serde_json::Value>,
    },
}

/// The browser commands this crate models, internally tagged on `name`: the
/// call's. See [Member tools] for the full semantics of each.
///
/// Each may name the [tab](BrowserTab::tab_id) it is for, and is for the
/// active one if it doesn't. Those with fields of their own have a
/// constructor, for an example or a test, that names none:
/// [`Self::in_tab`] does.
///
/// [Member tools]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#member-tools>
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "name", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Known {
    /// Load a page.
    #[non_exhaustive]
    Navigate {
        /// The url, or `back`, `forward` or `reload`. The API doesn't check
        /// it: refuse any scheme but `http` and `https`, which is meant if
        /// there is none.
        url: Cow<'static, str>,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Capture the viewport, as an image.
    #[non_exhaustive]
    Screenshot {
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Capture a region, enlarged, as an image.
    #[non_exhaustive]
    Zoom {
        /// `[x0, y0, x1, y1]`: the top left and bottom right corners.
        region: [u32; 4],
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Click the left mouse button.
    LeftClick(Click),
    /// Click the right mouse button.
    RightClick(Click),
    /// Click the middle mouse button.
    MiddleClick(Click),
    /// Click the left mouse button twice.
    DoubleClick(Click),
    /// Click the left mouse button three times.
    TripleClick(Click),
    /// Move the pointer over something.
    #[non_exhaustive]
    Hover {
        /// Over what.
        target: Target,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Press the left button in one place, and release it in another.
    #[non_exhaustive]
    LeftClickDrag {
        /// Where to press.
        from: Point,
        /// Where to release.
        target: Point,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Press the left button.
    #[non_exhaustive]
    LeftMouseDown {
        /// Where.
        target: Point,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Release the left button.
    #[non_exhaustive]
    LeftMouseUp {
        /// Where.
        target: Point,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Move the pointer.
    #[non_exhaustive]
    MouseMove {
        /// Where.
        target: Point,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Turn the scroll wheel.
    #[non_exhaustive]
    Scroll {
        /// Where.
        target: Point,
        /// Which way.
        scroll_direction: ScrollDirection,
        /// How many notches of the wheel, `1` to `10`; `3` if unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scroll_amount: Option<u32>,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Scroll until an element is in view.
    #[non_exhaustive]
    ScrollTo {
        /// The element.
        target: Element,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Type text at the focus.
    #[non_exhaustive]
    Type {
        /// The literal text.
        text: Cow<'static, str>,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Press a key.
    #[non_exhaustive]
    Key {
        /// The key, like `Enter`, a chord, like `ctrl+a`, or several with
        /// spaces between.
        text: Cow<'static, str>,
        /// How many times, `1` to `100`; once if unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeat: Option<u32>,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Hold a key down.
    #[non_exhaustive]
    HoldKey {
        /// The key or chord.
        text: Cow<'static, str>,
        /// For how many seconds, up to `30`.
        duration: f64,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Do nothing for a while.
    #[non_exhaustive]
    Wait {
        /// For how many seconds, up to `30`.
        duration: f64,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Read the page's accessibility tree, as text that gives each element a
    /// [reference](Element) like `[ref_2]`.
    #[non_exhaustive]
    ReadPage {
        /// Which elements; the visible ones if unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<Filter>,
        /// How deep to go; `15` if unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<u32>,
        /// Only the subtree of this element.
        #[serde(
            rename = "ref",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        reference: Option<Cow<'static, str>>,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Find up to 20 elements, as text like [`ReadPage`](Self::ReadPage)'s.
    #[non_exhaustive]
    Find {
        /// What to look for, in natural language.
        query: Cow<'static, str>,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Read the page's visible text.
    #[non_exhaustive]
    GetPageText {
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Set the value of a form's element.
    #[non_exhaustive]
    FormInput {
        /// The element.
        target: Element,
        /// Its new value.
        value: FormValue,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Set the files of a file input. [Optional](OPTIONAL_MEMBERS): the model
    /// writes the paths under the eyes of a page, so accept none [outside a
    /// directory] made for it.
    ///
    /// [outside a directory]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#upload-files>
    #[non_exhaustive]
    FileUpload {
        /// The file input.
        target: Element,
        /// Paths where you run the browser.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        paths: Option<Vec<Cow<'static, str>>>,
        /// Ids of files you have made ready.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        document_ids: Option<Vec<Cow<'static, str>>>,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Read the console's entries since the last read, one per line.
    /// [Optional](OPTIONAL_MEMBERS).
    #[non_exhaustive]
    ReadConsole {
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Read the network requests since the last read, one per line.
    /// [Optional](OPTIONAL_MEMBERS).
    #[non_exhaustive]
    ReadNetwork {
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Run JavaScript in the page. [Optional](OPTIONAL_MEMBERS): it has the
    /// page's privileges, its cookies among them.
    #[non_exhaustive]
    JavascriptExec {
        /// The code. Its last expression's value is the answer.
        text: Cow<'static, str>,
        /// The tab to act on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<Cow<'static, str>>,
    },
    /// Open a tab and make it the active one. This and the next three are
    /// answered with a [`BrowserState`] and nothing else.
    NewTab,
    /// List the tabs.
    ListTabs,
    /// Make a tab the active one.
    #[non_exhaustive]
    SwitchTab {
        /// Which.
        tab_id: Cow<'static, str>,
    },
    /// Close a tab.
    #[non_exhaustive]
    CloseTab {
        /// Which.
        tab_id: Cow<'static, str>,
    },
}

/// Where and how to click, in [`Known`]'s click commands.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Click {
    /// What to click.
    pub target: Target,
    /// Modifier keys to hold meanwhile, like `shift` or `ctrl+shift`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modifiers: Option<Cow<'static, str>>,
    /// The tab to act on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<Cow<'static, str>>,
}

/// [Where] a command acts.
///
/// [Where]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#targets-and-coordinates>
#[derive(Clone, Debug, Deserialize, Serialize, derive_more::From)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
#[non_exhaustive]
pub enum Target {
    /// At a point.
    Coordinate(Point),
    /// On an element.
    Ref(Element),
}

/// A point of the viewport, in pixels of the screenshots you return: the
/// `coordinate` kind of [`Target`].
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(tag = "type", rename = "coordinate")]
#[non_exhaustive]
pub struct Point {
    /// Pixels from the left.
    pub x: u32,
    /// Pixels from the top.
    pub y: u32,
}

/// An element of the page, by the reference you gave it in the answer to a
/// [`ReadPage`](Known::ReadPage) or [`Find`](Known::Find): the `ref` kind of
/// [`Target`]. If it no longer is there, say so in an error, and the model
/// reads the page again.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(tag = "type", rename = "ref")]
#[non_exhaustive]
pub struct Element {
    /// The reference, like `ref_2`.
    #[serde(rename = "ref")]
    pub reference: Cow<'static, str>,
}

/// Which elements a [`ReadPage`](Known::ReadPage) returns.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Filter {
    /// Only visible ones to interact with.
    Interactive,
    /// Those outside the viewport too.
    All,
}

/// The value a [`FormInput`](Known::FormInput) sets.
#[derive(
    Clone, Debug, Deserialize, Serialize, PartialEq, derive_more::From,
)]
#[serde(untagged)]
#[non_exhaustive]
pub enum FormValue {
    /// Whether a box is checked.
    Bool(bool),
    /// A number.
    Number(serde_json::Number),
    /// Text, or an option's value or text.
    Text(Cow<'static, str>),
}

impl Click {
    /// Click a [`Point`] or an [`Element`].
    pub fn new(target: impl Into<Target>) -> Self {
        Self {
            target: target.into(),
            modifiers: None,
            tab_id: None,
        }
    }

    /// Hold these [modifier keys](Self::modifiers) meanwhile.
    pub fn holding(mut self, keys: impl Into<Cow<'static, str>>) -> Self {
        self.modifiers = Some(keys.into());
        self
    }
}

impl Point {
    /// The point this many pixels from the left and the top.
    pub fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }
}

impl Element {
    /// The element you gave this reference, like `ref_2`.
    pub fn new(reference: impl Into<Cow<'static, str>>) -> Self {
        Self {
            reference: reference.into(),
        }
    }
}

impl From<&'static str> for FormValue {
    fn from(text: &'static str) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for FormValue {
    fn from(text: String) -> Self {
        Self::Text(text.into())
    }
}

impl Known {
    /// [`Navigate`](Self::Navigate) to this url.
    pub fn navigate(url: impl Into<Cow<'static, str>>) -> Self {
        Self::Navigate {
            url: url.into(),
            tab_id: None,
        }
    }

    /// A [`Screenshot`](Self::Screenshot).
    pub fn screenshot() -> Self {
        Self::Screenshot { tab_id: None }
    }

    /// A [`Zoom`](Self::Zoom) into `[x0, y0, x1, y1]`.
    pub fn zoom(region: [u32; 4]) -> Self {
        Self::Zoom {
            region,
            tab_id: None,
        }
    }

    /// [`Hover`](Self::Hover) over a [`Point`] or [`Element`].
    pub fn hover(target: impl Into<Target>) -> Self {
        Self::Hover {
            target: target.into(),
            tab_id: None,
        }
    }

    /// A [`LeftClickDrag`](Self::LeftClickDrag).
    pub fn left_click_drag(from: Point, target: Point) -> Self {
        Self::LeftClickDrag {
            from,
            target,
            tab_id: None,
        }
    }

    /// A [`LeftMouseDown`](Self::LeftMouseDown).
    pub fn left_mouse_down(target: Point) -> Self {
        Self::LeftMouseDown {
            target,
            tab_id: None,
        }
    }

    /// A [`LeftMouseUp`](Self::LeftMouseUp).
    pub fn left_mouse_up(target: Point) -> Self {
        Self::LeftMouseUp {
            target,
            tab_id: None,
        }
    }

    /// A [`MouseMove`](Self::MouseMove).
    pub fn mouse_move(target: Point) -> Self {
        Self::MouseMove {
            target,
            tab_id: None,
        }
    }

    /// A [`Scroll`](Self::Scroll), by the default amount if there is none.
    pub fn scroll(
        target: Point,
        scroll_direction: ScrollDirection,
        scroll_amount: Option<u32>,
    ) -> Self {
        Self::Scroll {
            target,
            scroll_direction,
            scroll_amount,
            tab_id: None,
        }
    }

    /// [`ScrollTo`](Self::ScrollTo) an element.
    pub fn scroll_to(target: Element) -> Self {
        Self::ScrollTo {
            target,
            tab_id: None,
        }
    }

    /// [`Type`](Self::Type) this text.
    pub fn type_text(text: impl Into<Cow<'static, str>>) -> Self {
        Self::Type {
            text: text.into(),
            tab_id: None,
        }
    }

    /// Press this [`Key`](Self::Key), `repeat` times if given.
    pub fn key(
        text: impl Into<Cow<'static, str>>,
        repeat: Option<u32>,
    ) -> Self {
        Self::Key {
            text: text.into(),
            repeat,
            tab_id: None,
        }
    }

    /// A [`HoldKey`](Self::HoldKey) for `duration` seconds.
    pub fn hold_key(text: impl Into<Cow<'static, str>>, duration: f64) -> Self {
        Self::HoldKey {
            text: text.into(),
            duration,
            tab_id: None,
        }
    }

    /// A [`Wait`](Self::Wait) of `duration` seconds.
    pub fn wait(duration: f64) -> Self {
        Self::Wait {
            duration,
            tab_id: None,
        }
    }

    /// A [`ReadPage`](Self::ReadPage) of all of it, or the subtree of
    /// `within`, by the defaults where there is `None`.
    pub fn read_page(
        filter: Option<Filter>,
        depth: Option<u32>,
        within: Option<Element>,
    ) -> Self {
        Self::ReadPage {
            filter,
            depth,
            reference: within.map(|element| element.reference),
            tab_id: None,
        }
    }

    /// [`Find`](Self::Find) elements by what they are.
    pub fn find(query: impl Into<Cow<'static, str>>) -> Self {
        Self::Find {
            query: query.into(),
            tab_id: None,
        }
    }

    /// A [`GetPageText`](Self::GetPageText).
    pub fn get_page_text() -> Self {
        Self::GetPageText { tab_id: None }
    }

    /// A [`FormInput`](Self::FormInput) of a value: a `bool`, a number, or
    /// text.
    pub fn form_input(target: Element, value: impl Into<FormValue>) -> Self {
        Self::FormInput {
            target,
            value: value.into(),
            tab_id: None,
        }
    }

    /// A [`FileUpload`](Self::FileUpload), of `paths`, `document_ids` or
    /// both.
    pub fn file_upload(
        target: Element,
        paths: Option<Vec<Cow<'static, str>>>,
        document_ids: Option<Vec<Cow<'static, str>>>,
    ) -> Self {
        Self::FileUpload {
            target,
            paths,
            document_ids,
            tab_id: None,
        }
    }

    /// A [`ReadConsole`](Self::ReadConsole).
    pub fn read_console() -> Self {
        Self::ReadConsole { tab_id: None }
    }

    /// A [`ReadNetwork`](Self::ReadNetwork).
    pub fn read_network() -> Self {
        Self::ReadNetwork { tab_id: None }
    }

    /// A [`JavascriptExec`](Self::JavascriptExec) of this code.
    pub fn javascript_exec(text: impl Into<Cow<'static, str>>) -> Self {
        Self::JavascriptExec {
            text: text.into(),
            tab_id: None,
        }
    }

    /// [`SwitchTab`](Self::SwitchTab) to this one.
    pub fn switch_tab(tab_id: impl Into<Cow<'static, str>>) -> Self {
        Self::SwitchTab {
            tab_id: tab_id.into(),
        }
    }

    /// [`CloseTab`](Self::CloseTab), this one.
    pub fn close_tab(tab_id: impl Into<Cow<'static, str>>) -> Self {
        Self::CloseTab {
            tab_id: tab_id.into(),
        }
    }

    /// Do this in the [tab](BrowserTab::tab_id) of this id. No change to one
    /// that is not for a tab ([`NewTab`](Self::NewTab),
    /// [`ListTabs`](Self::ListTabs)).
    pub fn in_tab(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        match &mut self {
            Self::LeftClick(Click { tab_id, .. })
            | Self::RightClick(Click { tab_id, .. })
            | Self::MiddleClick(Click { tab_id, .. })
            | Self::DoubleClick(Click { tab_id, .. })
            | Self::TripleClick(Click { tab_id, .. })
            | Self::Navigate { tab_id, .. }
            | Self::Screenshot { tab_id }
            | Self::Zoom { tab_id, .. }
            | Self::Hover { tab_id, .. }
            | Self::LeftClickDrag { tab_id, .. }
            | Self::LeftMouseDown { tab_id, .. }
            | Self::LeftMouseUp { tab_id, .. }
            | Self::MouseMove { tab_id, .. }
            | Self::Scroll { tab_id, .. }
            | Self::ScrollTo { tab_id, .. }
            | Self::Type { tab_id, .. }
            | Self::Key { tab_id, .. }
            | Self::HoldKey { tab_id, .. }
            | Self::Wait { tab_id, .. }
            | Self::ReadPage { tab_id, .. }
            | Self::Find { tab_id, .. }
            | Self::GetPageText { tab_id }
            | Self::FormInput { tab_id, .. }
            | Self::FileUpload { tab_id, .. }
            | Self::ReadConsole { tab_id }
            | Self::ReadNetwork { tab_id }
            | Self::JavascriptExec { tab_id, .. } => {
                *tab_id = Some(id.into());
            }
            Self::SwitchTab { tab_id } | Self::CloseTab { tab_id } => {
                *tab_id = id.into();
            }
            Self::NewTab | Self::ListTabs => {}
        }
        self
    }

    /// The [tab](BrowserTab::tab_id) this command names, if any.
    pub fn tab_id(&self) -> Option<&str> {
        match self {
            Self::LeftClick(Click { tab_id, .. })
            | Self::RightClick(Click { tab_id, .. })
            | Self::MiddleClick(Click { tab_id, .. })
            | Self::DoubleClick(Click { tab_id, .. })
            | Self::TripleClick(Click { tab_id, .. })
            | Self::Navigate { tab_id, .. }
            | Self::Screenshot { tab_id }
            | Self::Zoom { tab_id, .. }
            | Self::Hover { tab_id, .. }
            | Self::LeftClickDrag { tab_id, .. }
            | Self::LeftMouseDown { tab_id, .. }
            | Self::LeftMouseUp { tab_id, .. }
            | Self::MouseMove { tab_id, .. }
            | Self::Scroll { tab_id, .. }
            | Self::ScrollTo { tab_id, .. }
            | Self::Type { tab_id, .. }
            | Self::Key { tab_id, .. }
            | Self::HoldKey { tab_id, .. }
            | Self::Wait { tab_id, .. }
            | Self::ReadPage { tab_id, .. }
            | Self::Find { tab_id, .. }
            | Self::GetPageText { tab_id }
            | Self::FormInput { tab_id, .. }
            | Self::FileUpload { tab_id, .. }
            | Self::ReadConsole { tab_id }
            | Self::ReadNetwork { tab_id }
            | Self::JavascriptExec { tab_id, .. } => tab_id.as_deref(),
            Self::SwitchTab { tab_id } | Self::CloseTab { tab_id } => {
                Some(tab_id)
            }
            Self::NewTab | Self::ListTabs => None,
        }
    }
}

impl TryFrom<&Use> for Command {
    type Error = CommandError;

    fn try_from(call: &Use) -> Result<Self, Self::Error> {
        match call.toolset_name.as_deref() {
            Some(TOOLSET) => {
                Ok(toolset::command("name", &call.name, &call.input)?)
            }
            _ => Err(CommandError::OtherTool {
                name: call.name.clone().into_owned(),
                toolset: TOOLSET,
            }),
        }
    }
}

/// The call that makes this command, for an example or a test. Set its
/// [`id`](Use::with_id).
impl From<Command> for Use {
    fn from(command: Command) -> Self {
        toolset::call("name", TOOLSET, &command)
    }
}

impl From<Known> for Use {
    fn from(command: Known) -> Self {
        Command::Known(command).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Prompt,
        prompt::message::{Block, Image, MediaType},
        response,
        tool::{MethodDef, ServerMethodDef},
        utils::roundtrip,
    };

    fn calls(response: &str) -> Vec<Use> {
        let message: response::Message = roundtrip(response);
        message.tool_uses().cloned().collect()
    }

    fn fields(call: &Use) -> std::collections::BTreeSet<&str> {
        let input = call.input.as_object().unwrap();
        input.keys().map(String::as_str).collect()
    }

    /// Every member, as the model calls it: all are typed, and make the same
    /// call again.
    #[test]
    fn every_member_is_a_known_command() {
        let calls = calls(include_str!(
            "../../test/data/toolsets/browser_members.response.json"
        ));
        let mut names: Vec<_> = calls.iter().map(|c| c.name.as_ref()).collect();
        names.sort_unstable();
        names.dedup(); // the model made one call twice
        assert_eq!(names, MEMBERS);
        for call in &calls {
            assert_eq!(call.toolset_name.as_deref(), Some(TOOLSET));
            let command = Command::try_from(call).unwrap();
            let Command::Known(known) = &command else {
                panic!("{command:?}");
            };
            assert_eq!(
                known.tab_id(),
                call.input.get("tab_id").and_then(|id| id.as_str()),
            );
            // No field is dropped, and a duration of 1 is one of 1.0.
            let again = Use::from(command.clone());
            assert_eq!(fields(&again), fields(call));
            assert_eq!(Command::try_from(&again).unwrap(), command);
        }
        assert!(OPTIONAL_MEMBERS.iter().all(|name| MEMBERS.contains(name)));
    }

    #[test]
    fn targets_values_and_what_is_not_known() {
        let command = |name: &'static str, input: &str| {
            Command::try_from(
                &Use::new(name, serde_json::from_str(input).unwrap())
                    .with_toolset_name(TOOLSET),
            )
            .unwrap()
        };
        let point = r#"{"target":{"type":"coordinate","x":1,"y":2}}"#;
        let element = r#"{"target":{"type":"ref","ref":"ref_3"}}"#;
        for (input, target) in [
            (point, Target::from(Point::new(1, 2))),
            (
                element,
                Element {
                    reference: "ref_3".into(),
                }
                .into(),
            ),
        ] {
            let expected = Known::Hover {
                target,
                tab_id: None,
            };
            assert_eq!(command("hover", input), Command::Known(expected));
        }
        // Only a point will do here, and only an element there.
        for (name, input) in
            [("mouse_move", element), ("scroll_to", point), ("fly", "{}")]
        {
            assert!(
                matches!(command(name, input), Command::Unknown { name: n, .. }
                    if n == name)
            );
        }
        for (value, expected) in [
            ("true", FormValue::Bool(true)),
            (
                "3.5",
                FormValue::Number(serde_json::Number::from_f64(3.5).unwrap()),
            ),
            (r#""on""#, FormValue::Text("on".into())),
        ] {
            let input = format!(
                r#"{{"target":{{"type":"ref","ref":"ref_3"}},"value":{value}}}"#
            );
            assert!(matches!(command("form_input", &input),
                    Command::Known(Known::FormInput { value, .. })
                    if value == expected));
        }
        let other = Use::new("screenshot", serde_json::Value::Null)
            .with_toolset_name("computer");
        assert!(matches!(
            Command::try_from(&other),
            Err(CommandError::OtherTool { .. })
        ));
    }

    #[test]
    fn definitions_round_trip() {
        for (config, wire) in [
            (
                BrowserToolset::latest(),
                r#"{"type":"browser_toolset_20260801"}"#,
            ),
            (
                BrowserToolset::latest()
                    .enable(["read_console"])
                    .disable(["hold_key"])
                    .cache_1h(),
                r#"{"type":"browser_toolset_20260801","configs":{"hold_key":{"enabled":false},"read_console":{"enabled":true}},"cache_control":{"type":"ephemeral","ttl":"1h"}}"#,
            ),
        ] {
            let def: ServerMethodDef = roundtrip(wire);
            assert_eq!(def, ServerMethodDef::BrowserToolset(config.clone()));
            assert_eq!(MethodDef::from(config).name(), TOOLSET);
        }
        for version in BrowserToolsetVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
    }

    /// The conversation the API accepted, built here: text, an image, and
    /// the browser's state, alone and beside text.
    #[test]
    fn a_conversation_matches_the_captured_request() {
        let captured: Prompt = serde_json::from_str(include_str!(
            "../../test/data/requests/browser_result.json"
        ))
        .unwrap();
        let calls = calls(include_str!(
            "../../test/data/toolsets/browser_batch.response.json"
        ));
        let screenshot = "iVBORw0KGgoAAAANSUhEUgAAAUAAAADwAQAAAABZVoDGAAAANklEQVR42u3KMQEAAAwCIPuX1gr7BzfpUURRFEVRFEVRFEVRFEVRFEVRFEVRFEVRFEVRFMXPcYUzXKyOfwj7AAAAAElFTkSuQmCC";
        let page = || {
            BrowserTab::new("tab-1", "Example Domain", "https://example.com/")
        };
        let mut results: Vec<Block> = calls
            .iter()
            .map(|call| match Command::try_from(call).unwrap() {
                Command::Known(Known::Navigate { .. }) => call.result([
                    Block::text("Navigated to https://example.com/"),
                    BrowserState::default().tab(page().active()).into(),
                ]),
                Command::Known(Known::ReadPage { filter, .. }) => {
                    assert_eq!(filter, Some(Filter::Interactive));
                    call.result("link \"Learn more\" [ref_1]")
                }
                Command::Known(Known::NewTab) => call.result(
                    BrowserState::default()
                        .tab(page())
                        .tab(
                            BrowserTab::new("tab-2", "", "about:blank")
                                .active(),
                        )
                        .change(BrowserChange::tab_opened("tab-2")),
                ),
                Command::Known(Known::Screenshot { .. }) => call.result(
                    Image::from_parts(MediaType::Png, screenshot.into()),
                ),
                _ => call.result("OK"),
            })
            .map(Block::from)
            .collect();
        results.last_mut().unwrap().cache();
        assert_eq!(captured.messages[2].content.0, results);
    }

    /// As accepted by the API (`count_tokens`, 2026-12-23).
    #[test]
    fn downloads_round_trip() {
        let state: Block = roundtrip(
            r#"{"type":"browser_state","tabs":[{"tab_id":"t1","title":"a","url":"https://example.com/","active":true}],"state_changes":[{"type":"download_started","download_id":"d1","url":"https://example.com/a"},{"type":"download_completed","download_id":"d2","url":"https://example.com/b","path":"/tmp/b","size_bytes":3},{"type":"download_failed","download_id":"d3","url":"https://example.com/c","error":"x"}]}"#,
        );
        let url = |path: &str| format!("https://example.com/{path}");
        let built = BrowserState::default()
            .tab(BrowserTab::new("t1", "a", url("")).active())
            .change(BrowserChange::download_started("d1", url("a")))
            .change(BrowserChange::download_completed(
                "d2",
                url("b"),
                Some("/tmp/b".into()),
                Some(3),
            ))
            .change(BrowserChange::download_failed(
                "d3",
                url("c"),
                Some("x".into()),
            ));
        assert_eq!(state, built.into());
        // An empty list is a 400, so none is ever sent.
        assert_eq!(
            serde_json::to_string(&BrowserState::default()).unwrap(),
            r#"{"tabs":[]}"#
        );
    }
}
