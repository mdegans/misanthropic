//! Support for rendering to HTML using [`dioxus`].
use std::borrow::Cow;

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    cot::{ThoughtOrSpeech, ThoughtsAndSpeech},
    prompt::{
        self,
        message::{self, Block},
    },
};

/// Options for converting to a [`dioxus`] [`Element`]. The default shows speech
/// and images, and that there are thoughts, and hides the rest.
///
/// Documents, search results and container uploads have no option: each is
/// shown as a line of text. A compaction summary is never shown.
///
/// Start from the default, and set what is to differ:
///
/// ```
/// use misanthropic::dioxus::{Options, opts};
///
/// let options = Options::default()
///     .thought(opts::Thought::Hidden)
///     .system(opts::System::Show { class: "system".into() });
/// ```
#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Options {
    /// [`System`] prompt options.
    ///
    /// [`System`]: opts::System
    pub system: opts::System,
    /// Chain of [`Thought`] options.
    ///
    /// [`Thought`]: opts::Thought
    pub thought: opts::Thought,
    /// [`crate::tool::Use`] options.
    pub tool_use: opts::ToolUse,
    /// [`crate::tool::Result`] options.
    pub tool_result: opts::ToolResult,
    /// [`Image`] view options.
    ///
    /// [`Image`]: crate::prompt::message::Image
    pub image: opts::Image,
    /// Speech (visible text) options.
    pub speech: opts::Speech,
    /// Options for a block this crate doesn't know ([`Block::Other`]).
    #[serde(default)]
    pub unknown: opts::Unknown,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            system: opts::System::Hidden,
            // The user knows that the agent is thinking but not what.
            thought: opts::Thought::Placeholder {
                class: Cow::Borrowed("thought placeholder"),
            },
            tool_use: opts::ToolUse::Hidden,
            tool_result: opts::ToolResult::Hidden,
            image: opts::Image::Show {
                class: Cow::Borrowed("image show"),
            },
            speech: opts::Speech::Show {
                class: Cow::Borrowed("speech show"),
            },
            unknown: opts::Unknown::Hidden,
        }
    }
}

/// A setter per field.
macro_rules! setters {
    ($($field:ident: $type:ty),* $(,)?) => {
        impl Options {
            $(
                #[doc = concat!(
                    "Set [`", stringify!($field),
                    "`](Self#structfield.", stringify!($field), ")."
                )]
                pub fn $field(mut self, $field: $type) -> Self {
                    self.$field = $field;
                    self
                }
            )*
        }
    };
}

setters![
    system: opts::System,
    thought: opts::Thought,
    tool_use: opts::ToolUse,
    tool_result: opts::ToolResult,
    image: opts::Image,
    speech: opts::Speech,
    unknown: opts::Unknown,
];

/// Types for [`Options`].
pub mod opts {
    use super::*;

    /// A heading level.
    #[derive(Copy, Clone, Serialize, Deserialize)]
    #[non_exhaustive]
    pub enum HeadingLevel {
        /// `<h1>`.
        H1,
        /// `<h2>`.
        H2,
        /// `<h3>`.
        H3,
        /// `<h4>`.
        H4,
        /// `<h5>`.
        H5,
        /// `<h6>`.
        H6,
    }

    impl HeadingLevel {
        /// A heading [`Element`] of this level, with the text `content`.
        pub fn element(self, content: Cow<'static, str>) -> Element {
            match self {
                HeadingLevel::H1 => rsx!(h1 { "{content}" }),
                HeadingLevel::H2 => rsx!(h2 { "{content}" }),
                HeadingLevel::H3 => rsx!(h3 { "{content}" }),
                HeadingLevel::H4 => rsx!(h4 { "{content}" }),
                HeadingLevel::H5 => rsx!(h5 { "{content}" }),
                HeadingLevel::H6 => rsx!(h6 { "{content}" }),
            }
        }
    }

    // We don't require the markdown feature for dioxus support, but this might
    // be handy for those who do.
    #[cfg(feature = "markdown")]
    impl From<pulldown_cmark::HeadingLevel> for HeadingLevel {
        fn from(level: pulldown_cmark::HeadingLevel) -> Self {
            match level {
                pulldown_cmark::HeadingLevel::H1 => HeadingLevel::H1,
                pulldown_cmark::HeadingLevel::H2 => HeadingLevel::H2,
                pulldown_cmark::HeadingLevel::H3 => HeadingLevel::H3,
                pulldown_cmark::HeadingLevel::H4 => HeadingLevel::H4,
                pulldown_cmark::HeadingLevel::H5 => HeadingLevel::H5,
                pulldown_cmark::HeadingLevel::H6 => HeadingLevel::H6,
            }
        }
    }

    /// System prompt mode.
    #[derive(Clone, Serialize, Deserialize)]
    #[non_exhaustive]
    pub enum System {
        /// No element at all.
        Hidden,
        /// Placeholder.
        Placeholder {
            /// Classes to add.
            class: Cow<'static, str>,
        },
        /// Show full system prompt.
        Show {
            /// Classes to add.
            class: Cow<'static, str>,
        },
    }

    /// Thought mode.
    #[derive(Clone, Serialize, Deserialize)]
    #[non_exhaustive]
    pub enum Thought {
        /// Hide thoughts.
        Hidden,
        /// That there is a thought, but not what: "Thinking..." for one in
        /// [`cot`](crate::cot) tags, an empty element for a thinking block.
        Placeholder {
            /// Classes to add.
            class: Cow<'static, str>,
        },
        /// Show thoughts.
        Show {
            /// Classes to add.
            class: Cow<'static, str>,
        },
    }

    /// [`tool::Use`] options.
    ///
    /// [`tool::Use`]: crate::tool::Use
    #[derive(Clone, Serialize, Deserialize)]
    #[non_exhaustive]
    pub enum ToolUse {
        /// Hide tool use.
        Hidden,
        /// No content.
        Placeholder {
            /// Show name of tool being used as a heading.
            show_name: Option<HeadingLevel>,
            /// Classes to add.
            class: Cow<'static, str>,
        },
        /// Show tool use with JSON in a `<code>` block.
        Show {
            /// Show name of tool being used as a heading.
            show_name: Option<HeadingLevel>,
            /// Classes to add.
            class: Cow<'static, str>,
        },
    }

    /// [`crate::tool::Result`] options.
    #[derive(Clone, Serialize, Deserialize)]
    #[non_exhaustive]
    pub enum ToolResult {
        /// Hide tool result.
        Hidden,
        /// No content.
        // The tool result does not actually have the name so we can't show it,
        // however it's always paired with a tool use so we can show that name.
        Placeholder {
            /// Classes to add on error.
            error: Cow<'static, str>,
            /// Classes to add on success.
            ok: Cow<'static, str>,
        },
        /// Show tool result with JSON in a `<code>` block.
        Show {
            /// Classes to add on error.
            error: Cow<'static, str>,
            /// Classes to add on success.
            ok: Cow<'static, str>,
        },
    }

    /// [`Image`] options.
    ///
    /// [`Image`]: crate::prompt::message::Image
    #[derive(Clone, Serialize, Deserialize)]
    #[non_exhaustive]
    pub enum Image {
        /// Hide images.
        Hidden,
        /// No content.
        Placeholder {
            /// Classes to add.
            class: Cow<'static, str>,
        },
        /// Show images. One by file id has no data to show, so it is a line of
        /// text.
        Show {
            /// Classes to add.
            class: Cow<'static, str>,
        },
    }

    /// Unknown block options.
    #[derive(Clone, Default, Serialize, Deserialize)]
    #[non_exhaustive]
    pub enum Unknown {
        /// Hide unknown blocks.
        #[default]
        Hidden,
        /// The block's `type`, but not its content.
        Placeholder {
            /// Classes to add.
            class: Cow<'static, str>,
        },
    }

    /// Speech options. In a user's message they apply to all of its content,
    /// tool results included.
    #[derive(Clone, Serialize, Deserialize)]
    #[non_exhaustive]
    pub enum Speech {
        /// Hide speech (Why would you do this?).
        Hidden,
        /// No content. (Why would you do this?)
        Placeholder {
            /// Classes to add.
            class: Cow<'static, str>,
        },
        /// Show speech.
        Show {
            /// Classes to add.
            class: Cow<'static, str>,
        },
    }
}

fn hash<T: std::hash::Hash>(t: &[T]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    t.hash(&mut hasher);
    hasher.finish()
}

/// A type that can convert into an [`Element`].
pub trait IntoElement {
    /// Convert into an [`Element`] with custom options.
    ///
    /// `key` seeds the keys of the message list: each message is rendered as a
    /// keyed sibling (`key` combined with its index) so dioxus can move
    /// messages by identity. Every *other* sibling list is left unkeyed —
    /// dioxus 0.7 requires each fragment to be either all-keyed or all-unkeyed,
    /// and the inner lists contain conditionally-hidden (empty) blocks that
    /// can't carry a key.
    fn into_element_custom(self, key: u64, opts: &Options) -> Element;
}

// Start with the smallest possible example.
#[cfg(feature = "cot")]
impl IntoElement for ThoughtOrSpeech {
    #[allow(unused_variables)] // because macros break this lint
    fn into_element_custom(self, key: u64, opts: &Options) -> Element {
        match self {
            ThoughtOrSpeech::Thought(thought) => match &opts.thought {
                opts::Thought::Hidden => rsx!(),
                opts::Thought::Placeholder { class } => {
                    rsx!(div {
                        class: class.as_ref(),
                        "Thinking..."
                    })
                }
                opts::Thought::Show { class } => {
                    rsx!(div {
                        class: class.as_ref(),
                        "{thought}"
                    })
                }
            },
            ThoughtOrSpeech::Speech(speech) => match &opts.speech {
                opts::Speech::Hidden => rsx!(),
                opts::Speech::Placeholder { class } => {
                    rsx!(div {
                        class: class.as_ref(),
                    })
                }
                opts::Speech::Show { class } => {
                    rsx!(div {
                        class: class.as_ref(),
                        "{speech}"
                    })
                }
            },
        }
    }
}

impl IntoElement for &Block {
    fn into_element_custom(self, key: u64, opts: &Options) -> Element {
        #[allow(unused_variables)] // because macros break this lint
        match self {
            Block::Text {
                text,
                cache_control,
                ..
            } => {
                {
                    rsx!({
                        ThoughtsAndSpeech::new(text.as_ref()).enumerate().map(
                            |(i, ts)| {
                                ts.into_element_custom(
                                    hash(&[key, i as u64]),
                                    opts,
                                )
                            },
                        )
                    })
                }
                #[cfg(not(feature = "cot"))]
                {
                    rsx!(div {
                        class: "text",
                        class: if cache_control.is_some() { "cache" } else { "" },
                        {text.as_ref()}
                    })
                }
            }
            Block::Thought {
                thought: thinking,
                signature,
            } => match &opts.thought {
                opts::Thought::Hidden => rsx!(),
                opts::Thought::Placeholder { class } => {
                    rsx!(div {
                        id: signature.as_ref(),
                        class: class.as_ref(),
                    })
                }
                opts::Thought::Show { class } => {
                    rsx!(div {
                        id: signature.as_ref(),
                        class: class.as_ref(),
                        "{thinking}"
                    })
                }
            },
            Block::RedactedThought { signature } => match &opts.thought {
                opts::Thought::Hidden => rsx!(),
                opts::Thought::Placeholder { class } => {
                    rsx!(div {
                        id: signature.as_ref(),
                        class: class.as_ref(),
                    })
                }
                opts::Thought::Show { class } => {
                    rsx!(div {
                        id: signature.as_ref(),
                        class: format!("{} redacted", class),
                        "Anthropic redacted a thought."
                    })
                }
            },
            // Never shown: a summary can repeat what the system prompt says to
            // keep from the user.
            Block::Compaction { .. } => rsx!(),
            Block::Image {
                image: image @ message::Image::File { .. },
                ..
            } if matches!(opts.image, opts::Image::Show { .. }) => {
                // A Files API reference: there is no data or URL to show.
                rsx!(div {
                    class: "image",
                    {image.to_string()}
                })
            }
            Block::Image { image, .. } => match &opts.image {
                opts::Image::Hidden => rsx!(),
                opts::Image::Placeholder { class } => {
                    rsx!(div {
                        class: class.as_ref(),
                    })
                }
                opts::Image::Show { class } => {
                    rsx!(img {
                        class: class.as_ref(),
                        src: {
                            match image {
                                message::Image::Base64 { media_type, data } => {
                                    format!(
                                        "data:{};base64,{}",
                                        media_type, data
                                    )
                                }
                                message::Image::Url { url } => url.to_string(),
                                // Shown as text, above.
                                message::Image::File { .. } => String::new(),
                            }
                        }
                    })
                }
            },
            Block::ToolUse { call }
            | Block::ServerToolUse { call }
            | Block::McpToolUse { call, .. } => match &opts.tool_use {
                opts::ToolUse::Hidden => rsx!(),
                opts::ToolUse::Placeholder { show_name, class } => {
                    rsx!(div {
                        class: class.as_ref(),
                        {show_name.map(
                            |level| level.element(call.name.clone())
                        )}
                    })
                }
                opts::ToolUse::Show { show_name, class } => {
                    rsx!(
                        {show_name.map(
                            |level| level.element(call.name.clone())
                        )}
                        code {
                            lang: "json",
                            class: class.as_ref(),
                            {serde_json::to_string_pretty(call).unwrap()}
                        }
                    )
                }
            },
            Block::ToolResult { result } => match &opts.tool_result {
                opts::ToolResult::Hidden => rsx!(),
                opts::ToolResult::Placeholder { error, ok } => {
                    rsx!(div {
                        title: tool_result_title(result),
                        class: if result.is_error() {
                            error.as_ref()
                        } else {
                            ok.as_ref()
                        },
                    })
                }
                opts::ToolResult::Show { error, ok } => {
                    rsx!(code {
                        title: tool_result_title(result),
                        lang: "json",
                        class: if result.is_error() {
                            error.as_ref()
                        } else {
                            ok.as_ref()
                        },
                        {serde_json::to_string_pretty(result).unwrap()}
                    })
                }
            },
            Block::McpToolResult {
                content, is_error, ..
            } => match &opts.tool_result {
                opts::ToolResult::Hidden => rsx!(),
                opts::ToolResult::Placeholder { error, ok } => {
                    rsx!(div {
                        title: if *is_error { "Error" } else { "Ok" },
                        class: if *is_error {
                            error.as_ref()
                        } else {
                            ok.as_ref()
                        },
                    })
                }
                opts::ToolResult::Show { error, ok } => {
                    rsx!(code {
                        title: if *is_error { "Error" } else { "Ok" },
                        lang: "json",
                        class: if *is_error {
                            error.as_ref()
                        } else {
                            ok.as_ref()
                        },
                        {serde_json::to_string_pretty(content).unwrap()}
                    })
                }
            },
            Block::Document { source, .. } => {
                rsx!(div {
                    class: "document",
                    {source.to_string()}
                })
            }
            Block::SearchResult { result } => {
                rsx!(div {
                    class: "search-result",
                    {result.to_string()}
                })
            }
            Block::ContainerUpload { file_id, .. } => {
                rsx!(div {
                    class: "container-upload",
                    {format!("[Container upload (file:{file_id})]")}
                })
            }
            Block::WebSearchToolResult { content, .. } => {
                let is_error = matches!(
                    content,
                    message::WebSearchToolResultContent::Error(_)
                );
                match &opts.tool_result {
                    opts::ToolResult::Hidden => rsx!(),
                    opts::ToolResult::Placeholder { error, ok } => {
                        rsx!(div {
                            title: if is_error { "Error" } else { "Ok" },
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                        })
                    }
                    opts::ToolResult::Show { error, ok } => {
                        rsx!(code {
                            title: if is_error { "Error" } else { "Ok" },
                            lang: "json",
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                            {serde_json::to_string_pretty(content).unwrap()}
                        })
                    }
                }
            }
            Block::WebFetchToolResult { content, .. } => {
                let is_error = matches!(
                    content,
                    message::WebFetchToolResultContent::Error { .. }
                );
                match &opts.tool_result {
                    opts::ToolResult::Hidden => rsx!(),
                    opts::ToolResult::Placeholder { error, ok } => {
                        rsx!(div {
                            title: if is_error { "Error" } else { "Ok" },
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                        })
                    }
                    opts::ToolResult::Show { error, ok } => {
                        rsx!(code {
                            title: if is_error { "Error" } else { "Ok" },
                            lang: "json",
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                            {serde_json::to_string_pretty(content).unwrap()}
                        })
                    }
                }
            }
            Block::ToolSearchToolResult { content, .. } => {
                let is_error = matches!(
                    content,
                    message::ToolSearchToolResultContent::Error { .. }
                );
                match &opts.tool_result {
                    opts::ToolResult::Hidden => rsx!(),
                    opts::ToolResult::Placeholder { error, ok } => {
                        rsx!(div {
                            title: if is_error { "Error" } else { "Ok" },
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                        })
                    }
                    opts::ToolResult::Show { error, ok } => {
                        rsx!(code {
                            title: if is_error { "Error" } else { "Ok" },
                            lang: "json",
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                            {serde_json::to_string_pretty(content).unwrap()}
                        })
                    }
                }
            }
            Block::CodeExecutionToolResult { content, .. } => {
                // Failure is in-band (a non-zero exit code or an abort reason)
                // or a tool-level error.
                let is_error = match content {
                    message::CodeExecutionResultContent::Result {
                        return_code,
                        abort_reason,
                        ..
                    } => *return_code != 0 || abort_reason.is_some(),
                    message::CodeExecutionResultContent::Encrypted {
                        return_code,
                        ..
                    } => *return_code != 0,
                    message::CodeExecutionResultContent::Error { .. } => true,
                    message::CodeExecutionResultContent::Other(_) => false,
                };
                match &opts.tool_result {
                    opts::ToolResult::Hidden => rsx!(),
                    opts::ToolResult::Placeholder { error, ok } => {
                        rsx!(div {
                            title: if is_error { "Error" } else { "Ok" },
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                        })
                    }
                    opts::ToolResult::Show { error, ok } => {
                        rsx!(code {
                            title: if is_error { "Error" } else { "Ok" },
                            lang: "json",
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                            {serde_json::to_string_pretty(content).unwrap()}
                        })
                    }
                }
            }
            Block::BashCodeExecutionToolResult { content, .. } => {
                // Failure is in-band (non-zero exit) or a tool-level error.
                let is_error = match content {
                    message::BashCodeExecutionResultContent::Result {
                        return_code,
                        ..
                    } => *return_code != 0,
                    message::BashCodeExecutionResultContent::Error {
                        ..
                    } => true,
                    message::BashCodeExecutionResultContent::Other(_) => false,
                };
                match &opts.tool_result {
                    opts::ToolResult::Hidden => rsx!(),
                    opts::ToolResult::Placeholder { error, ok } => {
                        rsx!(div {
                            title: if is_error { "Error" } else { "Ok" },
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                        })
                    }
                    opts::ToolResult::Show { error, ok } => {
                        rsx!(code {
                            title: if is_error { "Error" } else { "Ok" },
                            lang: "json",
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                            {serde_json::to_string_pretty(content).unwrap()}
                        })
                    }
                }
            }
            Block::TextEditorCodeExecutionToolResult { content, .. } => {
                let is_error = matches!(
                    content,
                    message::TextEditorCodeExecutionResultContent::Error { .. }
                );
                match &opts.tool_result {
                    opts::ToolResult::Hidden => rsx!(),
                    opts::ToolResult::Placeholder { error, ok } => {
                        rsx!(div {
                            title: if is_error { "Error" } else { "Ok" },
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                        })
                    }
                    opts::ToolResult::Show { error, ok } => {
                        rsx!(code {
                            title: if is_error { "Error" } else { "Ok" },
                            lang: "json",
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                            {serde_json::to_string_pretty(content).unwrap()}
                        })
                    }
                }
            }
            Block::AdvisorToolResult { content, .. } => {
                let is_error = matches!(
                    content,
                    message::AdvisorToolResultContent::Error { .. }
                );
                match &opts.tool_result {
                    opts::ToolResult::Hidden => rsx!(),
                    opts::ToolResult::Placeholder { error, ok } => {
                        rsx!(div {
                            title: if is_error { "Error" } else { "Ok" },
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                        })
                    }
                    opts::ToolResult::Show { error, ok } => {
                        rsx!(code {
                            title: if is_error { "Error" } else { "Ok" },
                            lang: "json",
                            class: if is_error {
                                error.as_ref()
                            } else {
                                ok.as_ref()
                            },
                            {serde_json::to_string_pretty(content).unwrap()}
                        })
                    }
                }
            }
            // A `tool_reference` is tool-search plumbing, not user content,
            // and a `browser_state` only appears inside a tool result. Nor is a
            // change of tools, which is between app and model.
            Block::ToolReference { .. }
            | Block::Fallback { .. }
            | Block::McpToolListing { .. }
            | Block::BrowserState { .. }
            | Block::ToolAddition { .. }
            | Block::ToolRemoval { .. } => rsx!(),
            // What it says is never shown, only that it is there.
            Block::Other(block) => match &opts.unknown {
                opts::Unknown::Hidden => rsx!(),
                opts::Unknown::Placeholder { class } => {
                    rsx!(div {
                        class: class.as_ref(),
                        {format!("[Unknown block ({})]", block.kind())}
                    })
                }
            },
        }
    }
}

impl IntoElement for &message::Content {
    fn into_element_custom(self, key: u64, opts: &Options) -> Element {
        rsx!(div {
            class: "multi-part",
            {self
                .iter()
                .enumerate()
                .map(|(i, block)| block.into_element_custom(hash(&[key, i as u64]), opts))}
        })
    }
}

impl IntoElement for &message::Message {
    fn into_element_custom(self, key: u64, opts: &Options) -> Element {
        // The message is the one keyed sibling (see [`IntoElement`]); its inner
        // content stays unkeyed.
        rsx!(div {
            key: "{key}",
            class: if self.tool_result().is_some() {
                // We lie, because it really should be a separate role and it's
                // much easier to format this way.
                "tool"
            } else if self.role.is_user() {
                "user"
            } else if self.role.is_system() {
                "system"
            } else {
                "assistant"
            },
            class: "message",
            // This has to be implemented here and not in content because we
            // need to know the role. This is unfortunate because it's a bit
            // ugly.
            {if self.role.is_user() {
                // Users have no thoughts; gate their speech per options.
                match &opts.speech {
                    opts::Speech::Hidden => rsx!(),
                    opts::Speech::Placeholder { class } => {
                        rsx!(div {
                            class: class.as_ref(),
                        })
                    }
                    opts::Speech::Show { class } => {
                        rsx!(div {
                            class: class.as_ref(),
                            {self.content
                                .iter()
                                .enumerate()
                                .map(|(i, block)| block.into_element_custom(hash(&[key, i as u64]), opts))}
                        })
                    }
                }
            } else {
                rsx!(div {
                    class: "multi-part",
                    {self.content
                        .iter()
                        .enumerate()
                        .map(|(i, block)| block.into_element_custom(hash(&[key, i as u64]), opts))}
                })
            }}
        })
    }
}

impl IntoElement for &prompt::Prompt {
    fn into_element_custom(self, key: u64, opts: &Options) -> Element {
        rsx!(
            div {
                class: "prompt",
                if let Some(system) = &self.system {
                    match &opts.system {
                        opts::System::Hidden => rsx!(),
                        opts::System::Placeholder { class } => {
                            rsx!(div {
                                class: class.as_ref(),
                            })
                        }
                        opts::System::Show { class } => {
                            rsx!(div {
                                class: class.as_ref(),
                                {system.into_element_custom(hash(&[key, 1]), opts)}
                            })
                        }
                    }
                }
                div {
                    class: "messages",
                    {(2..).zip(self.messages.iter()).map(|(i, message)| {
                        message.into_element_custom(hash(&[key, i as u64]), opts)
                    })}
                }
            }
        )
    }
}

/// The `title` a tool result's element carries.
fn tool_result_title(result: &crate::tool::Result) -> &'static str {
    if result.is_error() {
        "Error"
    } else if result.is_running() {
        "Running"
    } else {
        "Ok"
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::prompt::message::{Message, Role};

    use crate::prompt::message::tests::every_block;

    fn block(value: serde_json::Value) -> Block {
        serde_json::from_value(value).unwrap()
    }

    fn prompt() -> prompt::Prompt {
        let blocks = every_block();
        prompt::Prompt {
            system: Some("Be brief.".into()),
            messages: vec![
                Message::new(Role::User, "What's 1?"),
                Message::new(Role::Assistant, blocks.clone()),
                Message::new(Role::User, blocks),
                Message::new(
                    Role::User,
                    block(json!({ "type": "tool_result",
                        "tool_use_id": "toolu_1", "content": "1" })),
                ),
                Message::new(Role::System, "Wrap up."),
            ],
            ..Default::default()
        }
    }

    fn render(opts: &Options) -> String {
        dioxus_ssr::render_element(prompt().into_element_custom(0, opts))
    }

    fn class(name: &str) -> Cow<'static, str> {
        Cow::Owned(name.to_string())
    }

    #[test]
    fn default_hides_tools_and_shows_speech() {
        let html = render(&Options::default());

        assert!(html.contains("Hi!"));
        assert!(html.contains("Thinking..."));
        assert!(!html.contains("hmm"), "thoughts are placeholders: {html}");
        assert!(!html.contains("print(1)"), "tools are hidden: {html}");
        assert!(!html.contains("Be brief."), "system is hidden: {html}");
        assert!(html.contains("data:image/png;base64,AAAA"));
        assert!(html.contains("https://example.com/a.png"));
        assert!(html.contains("[Document (text/plain)]"));
        assert!(!html.contains("recipe app"), "summary is hidden: {html}");
    }

    #[test]
    fn show_everything() {
        let opts = Options {
            system: opts::System::Show {
                class: class("system"),
            },
            thought: opts::Thought::Show {
                class: class("thought"),
            },
            tool_use: opts::ToolUse::Show {
                show_name: Some(opts::HeadingLevel::H2),
                class: class("tool-use"),
            },
            tool_result: opts::ToolResult::Show {
                error: class("tool-error"),
                ok: class("tool-ok"),
            },
            image: opts::Image::Show {
                class: class("image"),
            },
            speech: opts::Speech::Show {
                class: class("speech"),
            },
            unknown: opts::Unknown::Placeholder {
                class: class("unknown"),
            },
        };
        let html = render(&opts);

        assert!(html.contains("Be brief."));
        assert!(html.contains("hmm"));
        assert!(html.contains("Anthropic redacted a thought."));
        assert!(html.contains("print(1)"));
        assert!(html.contains("<h2>python</h2>"), "a tool's name: {html}");
        assert!(html.contains("tool-ok"));
        assert!(html.contains("tool-error"));
        assert!(html.contains("Traceback"));
        assert!(html.contains("class=\"system message\""));
        assert!(html.contains("class=\"tool message\""));
    }

    #[test]
    fn placeholders_carry_classes_not_content() {
        let opts = Options {
            system: opts::System::Placeholder {
                class: class("system-ph"),
            },
            thought: opts::Thought::Placeholder {
                class: class("thought-ph"),
            },
            tool_use: opts::ToolUse::Placeholder {
                show_name: Some(opts::HeadingLevel::H4),
                class: class("tool-use-ph"),
            },
            tool_result: opts::ToolResult::Placeholder {
                error: class("tool-error-ph"),
                ok: class("tool-ok-ph"),
            },
            image: opts::Image::Placeholder {
                class: class("image-ph"),
            },
            speech: opts::Speech::Placeholder {
                class: class("speech-ph"),
            },
            unknown: opts::Unknown::Placeholder {
                class: class("unknown"),
            },
        };
        let html = render(&opts);

        for class in [
            "system-ph",
            "thought-ph",
            "tool-use-ph",
            "tool-error-ph",
            "tool-ok-ph",
            "image-ph",
            "speech-ph",
        ] {
            assert!(html.contains(class), "missing {class}: {html}");
        }
        assert!(
            html.contains("<h4>python</h4>"),
            "tool name heading: {html}"
        );
        assert!(!html.contains("Be brief."));
        assert!(!html.contains("print(1)"));
        assert!(!html.contains("AAAA"));
    }

    #[test]
    fn hidden_renders_only_documents() {
        let opts = Options::default()
            .system(opts::System::Hidden)
            .thought(opts::Thought::Hidden)
            .tool_use(opts::ToolUse::Hidden)
            .tool_result(opts::ToolResult::Hidden)
            .image(opts::Image::Hidden)
            .speech(opts::Speech::Hidden)
            .unknown(opts::Unknown::Hidden);
        let html = render(&opts);

        assert!(!html.contains("Hi!"));
        assert!(!html.contains("Thinking..."));
        assert!(!html.contains("<img"));
        assert!(!html.contains("<code"));
        assert!(html.contains("[Document (text/plain)]"));
    }

    #[test]
    fn heading_levels() {
        use opts::HeadingLevel::*;

        for (level, tag) in [
            (H1, "h1"),
            (H2, "h2"),
            (H3, "h3"),
            (H4, "h4"),
            (H5, "h5"),
            (H6, "h6"),
        ] {
            let html = dioxus_ssr::render_element(level.element("x".into()));
            assert_eq!(html, format!("<{tag}>x</{tag}>"));
        }
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn heading_level_from_pulldown() {
        use pulldown_cmark::HeadingLevel as Md;

        for md in [Md::H1, Md::H2, Md::H3, Md::H4, Md::H5, Md::H6] {
            let ours: opts::HeadingLevel = md.into();
            let html = dioxus_ssr::render_element(ours.element("x".into()));
            assert_eq!(html, format!("<{md}>x</{md}>"));
        }
    }

    #[test]
    fn options_serde_roundtrip() {
        let json = serde_json::to_value(Options::default()).unwrap();
        let back: Options = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(back).unwrap(), json);
    }
}
