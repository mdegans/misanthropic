use std::ops::Deref;

use pulldown_cmark::HeadingLevel;
use serde::{Deserialize, Serialize};

/// Default [`Options`]: everything is off
pub const DEFAULT_OPTIONS: Options = Options {
    inner: pulldown_cmark::Options::empty(),
    tool_use: false,
    thinking: false,
    compaction: false,
    tool_results: false,
    system: false,
    attrs: false,
    heading_level: None,
    verbatim: false,
    readable_tools: false,
    tools: false,
    label_thoughts: false,
    settings: false,
    separators: false,
    unknown: false,
};

/// Verbose [`Options`]: all content (system prompt, tool uses and results,
/// thinking, compaction summaries, unknown blocks) and attributes, but not the
/// tool definitions or settings. For those, see [`Options::transcript`].
pub const VERBOSE_OPTIONS: Options = Options {
    inner: pulldown_cmark::Options::empty(),
    tool_use: true,
    thinking: true,
    compaction: true,
    tool_results: true,
    system: true,
    attrs: true,
    heading_level: None,
    verbatim: false,
    readable_tools: false,
    tools: false,
    label_thoughts: false,
    settings: false,
    separators: false,
    unknown: true,
};

mod serde_inner {
    use super::*;

    pub fn serialize<S>(
        options: &pulldown_cmark::Options,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        options.bits().serialize(serializer)
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<pulldown_cmark::Options, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let bits = u32::deserialize(deserializer)?;
        Ok(pulldown_cmark::Options::from_bits_truncate(bits))
    }
}

/// Options for parsing, generating, and rendering [`Markdown`]. Start from the
/// default, [`Options::verbose`] or [`Options::transcript`], then use the
/// setters, which turn something on, or set the fields.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(default)]
#[non_exhaustive]
pub struct Options {
    /// Inner [`pulldown_cmark::Options`].
    #[serde(with = "serde_inner")]
    pub inner: pulldown_cmark::Options,
    /// Whether to include the system prompt. A system message in the
    /// conversation is included either way.
    pub system: bool,
    /// Whether to include tool uses.
    pub tool_use: bool,
    /// Whether to include thinking ([`Block::Thought`], and with
    /// [`label_thoughts`] the mark where thinking was redacted). Off by
    /// default: most renderings are for an end user, who wants the answer
    /// rather than the reasoning.
    ///
    /// [`Block::Thought`]: crate::prompt::message::Block::Thought
    /// [`label_thoughts`]: Options::label_thoughts
    pub thinking: bool,
    /// Whether to include the summaries of [`Block::Compaction`]. Off by
    /// default, as they can repeat what the system prompt says to keep from
    /// the user.
    ///
    /// [`Block::Compaction`]: crate::prompt::message::Block::Compaction
    pub compaction: bool,
    /// Whether to include tool results.
    pub tool_results: bool,
    /// Whether to include attributes. Useful when converting to HTML.
    ///
    /// This adds:
    /// - `role` attribute to the [`Prompt`] and [`Message`]s. Possible values
    ///   are:
    ///   - `system` - for the system prompt
    ///   - `assistant` - for generated messages
    ///   - `tool` - for tool results
    ///   - `user` - for user messages
    ///   - `error` - for errors
    ///
    /// [`Prompt`]: crate::prompt::Prompt
    /// [`Message`]: crate::prompt::Message
    pub attrs: bool,
    /// Level of the headings, such as each message's. `None` is H3 (H5 for the
    /// `cot` types).
    pub heading_level: Option<HeadingLevel>,
    /// Pass text and thinking through exactly as given, rather than parsing
    /// them as Markdown and rendering them again (which normalizes them:
    /// `-` list markers become `*`, a `[` is escaped). For a reader who must
    /// see what a model saw, byte for byte. Markdown output only: HTML
    /// rendering ignores it, since verbatim text would pass as raw HTML.
    pub verbatim: bool,
    /// Render tool calls and results for reading: a call as a labelled line
    /// and its input as pretty JSON, a result as a labelled line and its
    /// content rendered with these same options, rather than each block as
    /// JSON (where a result's text is one escaped string). Applies where
    /// [`tool_use`] and [`tool_results`] include them. The calls and results of
    /// tools the API runs stay JSON.
    ///
    /// [`tool_use`]: Options::tool_use
    /// [`tool_results`]: Options::tool_results
    pub readable_tools: bool,
    /// Include a [`Prompt`]'s tool definitions, after the system prompt, and
    /// each tool offered or withdrawn later, where it was
    ///
    /// [`Prompt`]: crate::prompt::Prompt
    pub tools: bool,
    /// Label thinking as thinking, and mark where thinking was redacted,
    /// rather than rendering thinking like any text and redacted thinking
    /// as nothing. Applies where [`thinking`] includes it.
    ///
    /// [`thinking`]: Options::thinking
    pub label_thoughts: bool,
    /// Include a [`Prompt`]'s settings (model, `max_tokens`, thinking,
    /// `tool_choice`, `output_config` and the rest: everything but the
    /// system prompt, tools and messages), as JSON, after the system prompt
    ///
    /// [`Prompt`]: crate::prompt::Prompt
    pub settings: bool,
    /// A horizontal rule before each message's heading, so a message's
    /// start can't be mistaken for a heading inside the content before it
    pub separators: bool,
    /// Mark where there is a block this crate doesn't know
    /// ([`Block::Other`]), by its `type`. What it says is never rendered.
    ///
    /// [`Block::Other`]: crate::prompt::message::Block::Other
    pub unknown: bool,
}

impl Options {
    /// [`VERBOSE_OPTIONS`]
    pub fn verbose() -> Self {
        VERBOSE_OPTIONS
    }

    /// Set [`inner`], the options of the Markdown parser
    ///
    /// [`inner`]: Options::inner
    pub fn with_inner(mut self, inner: pulldown_cmark::Options) -> Self {
        self.inner = inner;
        self
    }

    /// Set [`attrs`] to true
    ///
    /// [`attrs`]: Options::attrs
    pub fn with_attrs(mut self) -> Self {
        self.attrs = true;
        self
    }

    /// Set the [`heading_level`]
    ///
    /// [`heading_level`]: Options::heading_level
    pub fn with_heading_level(
        mut self,
        level: impl Into<Option<HeadingLevel>>,
    ) -> Self {
        self.heading_level = level.into();
        self
    }

    /// Set [`tool_use`] to true
    ///
    /// [`tool_use`]: Options::tool_use
    pub fn with_tool_use(mut self) -> Self {
        self.tool_use = true;
        self
    }

    /// Set [`thinking`] to true
    ///
    /// [`thinking`]: Options::thinking
    pub fn with_thinking(mut self) -> Self {
        self.thinking = true;
        self
    }

    /// Set [`compaction`] to true
    ///
    /// [`compaction`]: Options::compaction
    pub fn with_compaction(mut self) -> Self {
        self.compaction = true;
        self
    }

    /// Set [`tool_results`] to true
    ///
    /// [`tool_results`]: Options::tool_results
    pub fn with_tool_results(mut self) -> Self {
        self.tool_results = true;
        self
    }

    /// Set [`system`] to true
    ///
    /// [`system`]: Options::system
    pub fn with_system(mut self) -> Self {
        self.system = true;
        self
    }

    /// Set [`verbatim`] to true
    ///
    /// [`verbatim`]: Options::verbatim
    pub fn verbatim(mut self) -> Self {
        self.verbatim = true;
        self
    }

    /// Set [`readable_tools`] to true
    ///
    /// [`readable_tools`]: Options::readable_tools
    pub fn readable_tools(mut self) -> Self {
        self.readable_tools = true;
        self
    }

    /// Set [`tools`] to true
    ///
    /// [`tools`]: Options::tools
    pub fn with_tools(mut self) -> Self {
        self.tools = true;
        self
    }

    /// Set [`label_thoughts`] to true
    ///
    /// [`label_thoughts`]: Options::label_thoughts
    pub fn label_thoughts(mut self) -> Self {
        self.label_thoughts = true;
        self
    }

    /// Set [`settings`] to true
    ///
    /// [`settings`]: Options::settings
    pub fn with_settings(mut self) -> Self {
        self.settings = true;
        self
    }

    /// Set [`separators`] to true
    ///
    /// [`separators`]: Options::separators
    pub fn separators(mut self) -> Self {
        self.separators = true;
        self
    }

    /// Set [`unknown`] to true
    ///
    /// [`unknown`]: Options::unknown
    pub fn with_unknown(mut self) -> Self {
        self.unknown = true;
        self
    }

    /// Everything a reader needs to see exactly what a model was sent: the
    /// system prompt, the settings, tool definitions, calls and results
    /// (readable), labelled thinking and compaction summaries, with text
    /// verbatim and each message set off by a rule. No attributes. A block
    /// this crate doesn't know ([`Block::Other`]) is named, not shown.
    ///
    /// Left out, as they have no text: how long a system message lasts
    /// ([`clear_at`]), a message that only sets the [`effort`], and where a
    /// fallback model took over ([`Block::Fallback`]). Also left out are the
    /// tools an MCP server listed ([`Block::McpToolListing`]) and, from the
    /// settings, resumption and fallback credit tokens.
    ///
    /// [`clear_at`]: crate::prompt::SystemMessage::clear_at
    /// [`effort`]: crate::prompt::SystemMessage::effort
    /// [`Block::Fallback`]: crate::prompt::message::Block::Fallback
    /// [`Block::McpToolListing`]: crate::prompt::message::Block::McpToolListing
    /// [`Block::Other`]: crate::prompt::message::Block::Other
    pub fn transcript() -> Self {
        Self {
            attrs: false,
            ..Self::verbose()
                .verbatim()
                .readable_tools()
                .with_tools()
                .label_thoughts()
                .with_settings()
                .separators()
        }
    }
}

#[cfg(feature = "markdown")]
impl From<pulldown_cmark::Options> for Options {
    fn from(inner: pulldown_cmark::Options) -> Self {
        Options {
            inner,
            ..Default::default()
        }
    }
}

/// A valid, immutable, Markdown string. It has been parsed and rendered. It can
/// be [`Display`]ed or dereferenced as a [`str`].
///
/// [`Display`]: std::fmt::Display
#[derive(Debug, derive_more::Display)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[display("{text}")]
pub struct Markdown {
    text: String,
}

impl From<Markdown> for String {
    fn from(markdown: Markdown) -> Self {
        markdown.text
    }
}

impl AsRef<str> for Markdown {
    fn as_ref(&self) -> &str {
        self.deref()
    }
}

impl std::borrow::Borrow<str> for Markdown {
    fn borrow(&self) -> &str {
        self.as_ref()
    }
}

impl std::ops::Deref for Markdown {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

/// Why a stream of events could not be written as Markdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The stream holds an event that parsing valid Markdown cannot
    /// produce, such as the end of a link that was never started. The
    /// events this crate generates do not; a hand-built stream can.
    #[error(
        "the events cannot be written as Markdown: one of them is not \
         something valid Markdown produces"
    )]
    UnexpectedEvent,
    /// The writer returned an error.
    #[error("writing the Markdown failed")]
    Write(#[from] std::fmt::Error),
}

// Not `From`, which would make the writer's crate part of the API.
fn writer_error(error: pulldown_cmark_to_cmark::Error) -> Error {
    use pulldown_cmark_to_cmark::Error as Cmark;

    match error {
        Cmark::FormatFailed(error) => Error::Write(error),
        Cmark::UnexpectedEvent => Error::UnexpectedEvent,
    }
}

impl Markdown {
    /// Write `events` as Markdown. Fails with [`Error::UnexpectedEvent`] if
    /// the stream is not one that parsing Markdown could have produced.
    pub fn try_from_events<'a>(
        events: impl Iterator<Item = pulldown_cmark::Event<'a>>,
    ) -> Result<Self, Error> {
        let mut text = String::new();
        pulldown_cmark_to_cmark::cmark(events, &mut text)
            .map_err(writer_error)?;
        Ok(Markdown { text })
    }
}

#[cfg(any(test, feature = "partial-eq"))]
impl PartialEq<str> for Markdown {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

/// `text` as events that render to exactly `text`: an HTML block, which the
/// Markdown writer passes through unescaped. Used by [`Options::verbatim`].
pub(crate) fn verbatim_events(
    text: &str,
) -> impl Iterator<Item = pulldown_cmark::Event<'_>> {
    use pulldown_cmark::{CowStr, Event, Tag, TagEnd};

    // The block must end in a newline, or the next block's first line
    // joins its last (a result's text ran into the next result's label)
    let text: CowStr<'_> = if text.ends_with('\n') {
        text.into()
    } else {
        format!("{text}\n").into()
    };
    [
        Event::Start(Tag::HtmlBlock),
        Event::Html(text),
        Event::End(TagEnd::HtmlBlock),
    ]
    .into_iter()
}

/// A labelled paragraph: `**label**` and the rest as text. Used to head tool
/// calls, tool results and thinking under [`Options::readable_tools`] and
/// [`Options::label_thoughts`].
pub(crate) fn label_events<'a>(
    label: &'a str,
    rest: impl Into<pulldown_cmark::CowStr<'a>>,
) -> impl Iterator<Item = pulldown_cmark::Event<'a>> {
    use pulldown_cmark::{Event, Tag, TagEnd};

    [
        Event::Start(Tag::Paragraph),
        Event::Start(Tag::Strong),
        Event::Text(label.into()),
        Event::End(TagEnd::Strong),
        Event::Text(rest.into()),
        Event::End(TagEnd::Paragraph),
    ]
    .into_iter()
}

/// A trait for types that can be converted to [`Markdown`]
///
/// # Note
///
/// - Any of these methods returning an iterator of [`pulldown_cmark::Event`]s
///   can be used to render to html using [`pulldown_cmark::html::push_html`]
///   and other similar functions.
/// - Implementers should guarantee tags are properly closed and nested.
pub trait ToMarkdown {
    /// Render the type to a [`Markdown`] string with [`DEFAULT_OPTIONS`].
    ///
    /// The [`Error`] is for an implementor whose events are not valid
    /// Markdown; this crate's own types do not produce it.
    fn markdown(&self) -> Result<Markdown, Error> {
        Markdown::try_from_events(self.markdown_events())
    }

    /// Render the type to a [`Markdown`] string with custom [`Options`].
    fn markdown_custom(&self, options: Options) -> Result<Markdown, Error> {
        Markdown::try_from_events(self.markdown_events_custom(options))
    }

    /// Render the type to a [`Markdown`] string with [`VERBOSE_OPTIONS`].
    fn markdown_verbose(&self) -> Result<Markdown, Error> {
        self.markdown_custom(VERBOSE_OPTIONS)
    }

    /// Render the markdown to a type implementing [`std::fmt::Write`] with
    /// [`DEFAULT_OPTIONS`].
    fn write_markdown(
        &self,
        writer: &mut dyn std::fmt::Write,
    ) -> std::fmt::Result {
        self.write_markdown_custom(writer, DEFAULT_OPTIONS)
    }

    /// Render the markdown to a type implementing [`std::fmt::Write`] with
    /// custom [`Options`]. A [`std::fmt::Error`] cannot say why: events that
    /// are not valid Markdown ([`Error::UnexpectedEvent`]) come back as one
    /// too. [`Self::markdown_custom`] tells the two apart.
    fn write_markdown_custom(
        &self,
        writer: &mut dyn std::fmt::Write,
        options: Options,
    ) -> std::fmt::Result {
        use pulldown_cmark_to_cmark::cmark;

        let events = self.markdown_events_custom(options);
        cmark(events, writer).map_err(|_| std::fmt::Error)?;
        Ok(())
    }

    /// Return an iterator of [`pulldown_cmark::Event`]s with
    /// [`DEFAULT_OPTIONS`].
    fn markdown_events(
        &self,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        self.markdown_events_custom(DEFAULT_OPTIONS)
    }

    /// Return an iterator of [`pulldown_cmark::Event`]s with custom
    /// [`Options`].
    fn markdown_events_custom(
        &self,
        options: Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_>;
}

static_assertions::assert_obj_safe!(ToMarkdown);

impl Default for Options {
    fn default() -> Self {
        DEFAULT_OPTIONS
    }
}

/// `value` as JSON, to show: over several lines if `pretty`. A value that has
/// no JSON says so in its place.
pub(crate) fn json(value: &impl serde::Serialize, pretty: bool) -> String {
    match pretty {
        true => serde_json::to_string_pretty(value),
        false => serde_json::to_string(value),
    }
    .unwrap_or_else(|error| format!("(can't be shown as JSON: {error})"))
}

#[cfg(test)]
mod tests {
    use crate::prompt::{Message, message::Role};

    use super::*;

    use std::borrow::Borrow;

    #[test]
    fn test_options_serde() {
        let options = Options::default();

        let json = serde_json::to_string(&options).unwrap();
        let options2: Options = serde_json::from_str(&json).unwrap();

        assert!(options == options2);
    }

    #[test]
    fn test_options_from_pulldown() {
        let inner = pulldown_cmark::Options::empty();
        let options: Options = inner.into();
        assert_eq!(options.inner, inner);
    }

    #[test]
    fn test_options_verbose() {
        let options = Options::verbose();
        assert!(options.tool_use);
        assert!(options.tool_results);
        assert!(options.system);
    }

    /// Events that no Markdown parses to are an error, not a panic: here
    /// a link ends that never began.
    #[test]
    fn events_that_are_not_markdown_are_an_error() {
        use pulldown_cmark::{Event, TagEnd};

        let stray = [Event::End(TagEnd::Link)];
        let error = Markdown::try_from_events(stray.into_iter()).err();
        assert_eq!(error, Some(Error::UnexpectedEvent));
        let said = Error::UnexpectedEvent.to_string();
        assert!(said.contains("cannot be written as Markdown"), "{said}");
    }

    #[test]
    fn test_markdown() {
        let expected = "Hello, **world**!";
        let events = pulldown_cmark::Parser::new(expected);
        let markdown = Markdown::try_from_events(events).unwrap();
        let actual: &str = markdown.borrow();
        assert_eq!(actual, expected);
        assert!(&markdown == expected);
        let markdown: String = markdown.into();
        assert_eq!(markdown, expected);
    }

    #[test]
    fn test_message_markdown() {
        let message = Message::new(Role::User, "Hello, **world**!");

        assert_eq!(
            message.markdown().unwrap().as_ref(),
            "### User\n\nHello, **world**!"
        );
    }

    /// What a reader of a transcript needs: the text as the model saw it,
    /// the tool definitions, and calls and results it can read
    #[test]
    fn transcript_options_show_what_the_model_saw() {
        use crate::prompt::{Message, Prompt, message::Role};
        use crate::tool::{self, CustomMethodDef, MethodDef};
        use serde_json::json;

        let read = "## A post\n[post_id: 4d1f3047]\n\n- a comment\n- another";
        let prompt = Prompt {
            system: Some("You are *an agent*.\n- one rule".into()),
            tools: Some(vec![MethodDef::Custom(CustomMethodDef {
                name: "get_content".into(),
                description: "Read anything.".into(),
                schema: json!({"type": "object", "properties": {}}),
                cache_control: None,
                strict: None,
                defer_loading: None,
                eager_input_streaming: None,
                input_examples: None,
                allowed_callers: None,
            })]),
            messages: vec![
                Message::new(Role::User, "Read [this] - please"),
                tool::Use::new("get_content", json!({"id": "4d1f3047"}))
                    .with_id("toolu_1")
                    .into(),
                tool::Result::new("toolu_1", read).into(),
            ],
            ..Default::default()
        };
        let md = prompt
            .markdown_custom(Options::transcript())
            .unwrap()
            .to_string();

        // Text exactly as given, nothing escaped or re-listed
        assert!(md.contains("You are *an agent*.\n- one rule"), "{md}");
        assert!(md.contains("Read [this] - please"), "{md}");
        // The definition, by name, with its description
        assert!(
            md.contains("### Tools") && md.contains("`get_content`"),
            "{md}"
        );
        assert!(md.contains("Read anything."), "{md}");
        // The call: labelled, input alone, pretty
        assert!(
            md.contains("**Tool call** `get_content` (`toolu_1`)"),
            "{md}"
        );
        assert!(md.contains("\"id\": \"4d1f3047\""), "{md}");
        // The result: labelled, its text as text, not escaped JSON
        assert!(md.contains("**Tool result** for `toolu_1`"), "{md}");
        assert!(md.contains(read), "{md}");
        assert!(!md.contains("\\n"), "no escaped newlines: {md}");
        // No attributes in Markdown meant for reading
        assert!(!md.contains("role="), "{md}");
        // Each message set off by a rule; the settings shown
        assert!(md.contains("---\n\n### User"), "{md}");
        assert!(
            md.contains("### Settings") && md.contains("\"max_tokens\""),
            "{md}"
        );
        assert!(
            !md.contains("\"messages\""),
            "the settings leave out messages: {md}"
        );
    }

    /// The settings are for a reader, who gets no token to spend.
    #[test]
    fn settings_leave_out_tokens() {
        use crate::prompt::{Prompt, ResumptionToken};

        let prompt = Prompt::user("Hi!")
            .fallback_credit_token("s3cr3t")
            .resumption(ResumptionToken::from("s3cr3t"));
        let options = Options {
            settings: true,
            ..Options::default()
        };
        let md = prompt.markdown_custom(options).unwrap().to_string();
        assert!(md.contains("\"resumption\""), "{md}");
        assert!(!md.contains("s3cr3t"), "{md}");
    }

    /// A message of several results is headed Tool even when its last is an
    /// error; each result says its own. Verbatim text is set off from the
    /// next block by a blank line. A definition is shown whole.
    #[test]
    fn transcript_mixed_results_blank_lines_and_strict() {
        use crate::prompt::{
            Prompt,
            message::{Block, Content, Message, Role},
        };
        use crate::tool::{self, CustomMethodDef, MethodDef};
        use serde_json::json;

        let results: Content = vec![
            Block::ToolResult {
                result: tool::Result::new("t1", "Vote recorded"),
            },
            Block::ToolResult {
                result: tool::Result::new("t2", "No community").error(),
            },
        ]
        .into();
        let prompt = Prompt {
            system: Some("The end of the system prompt.".into()),
            tools: Some(vec![MethodDef::Custom(CustomMethodDef {
                name: "cast_vote".into(),
                description: "Vote.".into(),
                schema: json!({"type": "object", "properties": {}}),
                cache_control: None,
                strict: Some(true),
                defer_loading: None,
                eager_input_streaming: None,
                input_examples: None,
                allowed_callers: None,
            })]),
            messages: vec![Message::new(Role::User, results)],
            ..Default::default()
        };
        let md = prompt
            .markdown_custom(Options::transcript())
            .unwrap()
            .to_string();
        assert!(
            md.contains("### Tool\n") && !md.contains("### Error"),
            "{md}"
        );
        assert!(
            md.contains("Vote recorded\n\n**Tool result** for `t2`, an error"),
            "{md}"
        );
        assert!(md.contains("The end of the system prompt.\n\n"), "{md}");
        assert!(md.contains("\"strict\": true"), "{md}");
        // Without readable tools, an error last still heads the message
        let plain = prompt
            .markdown_custom(Options::verbose())
            .unwrap()
            .to_string();
        assert!(plain.contains("### Error"), "{plain}");
    }

    #[test]
    fn thinking_is_labelled_and_redaction_marked() {
        use crate::prompt::message::{Block, Content};

        let content: Content = vec![
            Block::Thought {
                thought: "First, the *facts*.".into(),
                signature: "sig".into(),
            },
            Block::RedactedThought {
                signature: "x".into(),
            },
        ]
        .into();
        // Shown, unlabelled: thinking like any text, redaction as nothing
        let plain = content
            .markdown_custom(Options::default().with_thinking())
            .unwrap()
            .to_string();
        assert!(!plain.contains("Thinking"), "{plain}");
        assert!(plain.contains("facts"), "{plain}");
        let labelled = content
            .markdown_custom(
                Options::default()
                    .with_thinking()
                    .label_thoughts()
                    .verbatim(),
            )
            .unwrap()
            .to_string();
        assert!(labelled.contains("**Thinking**"), "{labelled}");
        assert!(labelled.contains("First, the *facts*."), "{labelled}");
        assert!(labelled.contains("**Thinking** (redacted)"), "{labelled}");
    }

    /// A summary is hidden by default, and labelled when shown.
    #[test]
    fn compaction_is_hidden_by_default() {
        use crate::prompt::message::{Block, Content};

        let block = |content: Option<&'static str>| Block::Compaction {
            content: content.map(Into::into),
            encrypted_content: None,
            signature: None,
            tool_changes: None,
            cache_control: None,
        };
        let content: Content =
            vec![block(Some("They *like* lamps.")), block(None)].into();
        assert!(content.to_string().is_empty(), "{content}");
        for options in [
            Options::default().with_compaction(),
            Options::verbose(),
            Options::transcript(),
        ] {
            let md = content.markdown_custom(options).unwrap().to_string();
            assert!(
                md.contains("**Compaction**\n\nThey *like* lamps."),
                "{md}"
            );
            assert!(md.contains("**Compaction** (no summary)"), "{md}");
        }
    }

    /// #171: thinking is hidden by default, labelled or not, and the
    /// redaction mark with it; `with_thinking` brings both back.
    #[test]
    fn thinking_is_hidden_by_default() {
        use crate::prompt::message::{Block, Content};

        let content: Content = vec![
            Block::Thought {
                thought: "secret plan".into(),
                signature: "sig".into(),
            },
            Block::RedactedThought {
                signature: "x".into(),
            },
            Block::Text {
                text: "The answer.".into(),
                cache_control: None,
                citations: None,
            },
        ]
        .into();
        for options in [
            Options::default(),
            Options::default().label_thoughts(),
            Options::default().label_thoughts().verbatim(),
        ] {
            let md = content.markdown_custom(options).unwrap().to_string();
            assert!(md.contains("The answer."), "{md}");
            assert!(!md.contains("secret plan"), "{md}");
            assert!(!md.contains("Thinking"), "{md}");
        }
        // `Display` renders with the defaults, so it hides thinking too.
        let shown = content.to_string();
        assert!(shown.contains("The answer.") && !shown.contains("secret"));
        let block = content.first().unwrap().to_string();
        assert!(block.is_empty(), "{block}");

        let md = content
            .markdown_custom(Options::default().with_thinking())
            .unwrap()
            .to_string();
        assert!(md.contains("secret plan"), "{md}");
    }

    #[test]
    fn each_option_and_its_branches() {
        use crate::prompt::{
            Prompt,
            message::{Block, Content},
        };
        use crate::tool::{self, MethodDef, ServerMethodDef};

        // Builders set exactly their field
        let o = Options::default();
        assert!(o.verbatim().verbatim && !o.verbatim);
        assert!(o.with_thinking().thinking && !o.thinking);
        assert!(o.readable_tools().readable_tools);
        assert!(o.with_tools().tools);
        assert!(o.label_thoughts().label_thoughts);
        assert!(o.with_settings().settings && o.separators().separators);
        let t = Options::transcript();
        assert!(t.verbatim && t.readable_tools && t.tools && t.label_thoughts);
        assert!(t.settings && t.separators);
        assert!(t.system && t.tool_use && t.tool_results && !t.attrs);
        assert!(t.thinking && Options::verbose().thinking);

        // Thinking: verbatim alone, labelled alone
        let thought: Content = vec![Block::Thought {
            thought: "- a *plan*".into(),
            signature: "sig".into(),
        }]
        .into();
        let o = o.with_thinking();
        let verbatim =
            thought.markdown_custom(o.verbatim()).unwrap().to_string();
        assert!(
            verbatim.contains("- a *plan*") && !verbatim.contains("Thinking")
        );
        let labelled = thought
            .markdown_custom(o.label_thoughts())
            .unwrap()
            .to_string();
        assert!(labelled.contains("**Thinking**") && labelled.contains("plan"));

        // An error result says so; readable without tool_results shows nothing
        let error = tool::Result::new("toolu_9", "it broke").error();
        let shown = error
            .markdown_custom(Options::transcript())
            .unwrap()
            .to_string();
        assert!(
            shown.contains("**Tool result** for `toolu_9`, an error"),
            "{shown}"
        );
        let running = tool::Result::running("toolu_9", "Started job 12.")
            .markdown_custom(Options::transcript())
            .unwrap()
            .to_string();
        assert!(
            running.contains("**Tool result** for `toolu_9`, still running"),
            "{running}"
        );
        assert!(shown.contains("it broke"));
        assert!(
            error
                .markdown_custom(o.readable_tools())
                .unwrap()
                .to_string()
                .is_empty()
        );

        // A server tool's definition is its JSON
        let prompt = Prompt {
            tools: Some(vec![MethodDef::Server(
                ServerMethodDef::tool_search_regex(),
            )]),
            ..Default::default()
        };
        let defs = prompt
            .markdown_custom(Options::transcript())
            .unwrap()
            .to_string();
        assert!(
            defs.contains("### Tools") && defs.contains("```json"),
            "{defs}"
        );
        // ...and no tools heading without the option, or with none defined
        assert!(
            !prompt
                .markdown_custom(Options::verbose())
                .unwrap()
                .to_string()
                .contains("Tools")
        );
        assert!(
            !Prompt::default()
                .markdown_custom(t)
                .unwrap()
                .to_string()
                .contains("Tools")
        );
    }

    #[test]
    fn verbatim_text_renders_exactly() {
        let text =
            "- a list [post_id: 1]\n- *not* emphasis_here\n\n## A heading\n";
        let rendered =
            Markdown::try_from_events(verbatim_events(text)).unwrap();
        assert_eq!(rendered.as_ref().trim_end(), text.trim_end());
    }

    #[test]
    fn test_options_with_system() {
        let options = Options::default().with_system();
        assert!(options.system);
    }
}
