use std::ops::Deref;

use pulldown_cmark::html::push_html;

use crate::markdown::ToMarkdown;

pub use crate::markdown::{DEFAULT_OPTIONS, Options, VERBOSE_OPTIONS};

/// Where a link or image leads when its own URL is blocked. See [`Html`].
const BLOCKED: &str = "about:blank#blocked";

/// HTML rendered from Markdown events, in a [`String`]. It is well formed if
/// their tags are closed and nested, as those of parsed Markdown are.
///
/// Raw HTML in the Markdown is escaped, and shown as text. A link or image
/// whose URL can run a script (`javascript:`, `vbscript:`) or reach out of the
/// web (`file:`, or `data:` other than a PNG, GIF, JPEG or WebP image) leads to
/// `about:blank#blocked` in its place: the schemes [`cmark`] leaves out. Any
/// other is kept. A heading keeps its id, its classes and its `dir`, `lang`,
/// `role` and `title`, and no other attribute.
///
/// [`cmark`]: <https://github.com/commonmark/cmark#security>
#[derive(derive_more::Display)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[display("{inner}")]
pub struct Html {
    inner: String,
}

/// Whether `url`'s scheme is one that [`Html`] blocks.
fn is_blocked(url: &str) -> bool {
    // Browsers skip these before a scheme, and some of them within it.
    let url: String = url
        .chars()
        .filter(|c| !c.is_ascii_control() && *c != ' ')
        // Enough for the longest prefix below.
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase();
    let is = |prefix: &&str| url.starts_with(*prefix);
    ["javascript:", "vbscript:", "file:"].iter().any(is)
        || (is(&"data:")
            && ![
                "data:image/png",
                "data:image/gif",
                "data:image/jpeg",
                "data:image/webp",
            ]
            .iter()
            .any(is))
}

/// The attributes a heading keeps, beside its id and classes. Not a list of the
/// bad ones: `onclick` runs a script, but so can `a/onclick`, as HTML ends a
/// name at the `/`; `style` loads what it names; and a page's own scripts may
/// act on any `data-*`.
const ATTRIBUTES: [&str; 4] = ["dir", "lang", "role", "title"];

/// Each as raw HTML, and so escaped: it is shown as text.
impl<'a> FromIterator<&'a str> for Html {
    fn from_iter<T: IntoIterator<Item = &'a str>>(iter: T) -> Self {
        let mut html = Html {
            inner: String::new(),
        };
        html.extend(
            iter.into_iter()
                .map(|s| pulldown_cmark::Event::Html(s.into())),
        );
        html
    }
}

impl Html {
    /// Create a new `Html` from a stream of markdown events.
    pub fn from_events<'a>(
        events: impl Iterator<Item = pulldown_cmark::Event<'a>>,
    ) -> Self {
        events.collect::<Html>()
    }

    /// Extend the HTML with a stream of markdown events.
    pub fn extend<'a, It>(
        &mut self,
        events: impl IntoIterator<Item = pulldown_cmark::Event<'a>, IntoIter = It>,
    ) where
        It: Iterator<Item = pulldown_cmark::Event<'a>>,
    {
        use pulldown_cmark::{CowStr, Event, Tag, TagEnd};
        use std::borrow::Cow;
        use xml::escape::escape_str_pcdata;

        // What is rendered can be untrusted, so raw HTML is escaped to prevent
        // XSS. Only that: `push_html` writes it as it is, and escapes all else
        // (text, code, math, attributes) itself.
        let escape_pcdata = |cow_str: CowStr<'a>| -> CowStr<'a> {
            // This is necessary because `escape_str_pcdata` does not have
            // lifetime annotations, although it could since it doesn't copy the
            // string and this is documented.
            match escape_str_pcdata(cow_str.as_ref()) {
                Cow::Borrowed(_) => cow_str,
                Cow::Owned(s) => s.into(),
            }
        };
        // Nor does it look at where a link leads.
        let allow = |url: CowStr<'a>| match is_blocked(&url) {
            true => BLOCKED.into(),
            false => url,
        };

        let raw: It = events.into_iter();
        let escaped = raw.map(|e| {
            match e {
                // Without this the escaping test fails because the paragraph
                // tags are missing because of how the markdown is parsed. We
                // always want message content to be in paragraphs.
                Event::Start(Tag::HtmlBlock) => Event::Start(Tag::CodeBlock(
                    pulldown_cmark::CodeBlockKind::Fenced("html".into()),
                )),
                Event::End(TagEnd::HtmlBlock) => Event::End(TagEnd::CodeBlock),
                Event::Html(cow_str) => Event::Html(escape_pcdata(cow_str)),
                Event::InlineHtml(cow_str) => {
                    Event::InlineHtml(escape_pcdata(cow_str))
                }
                Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    id,
                }) => Event::Start(Tag::Link {
                    link_type,
                    dest_url: allow(dest_url),
                    title,
                    id,
                }),
                Event::Start(Tag::Image {
                    link_type,
                    dest_url,
                    title,
                    id,
                }) => Event::Start(Tag::Image {
                    link_type,
                    dest_url: allow(dest_url),
                    title,
                    id,
                }),
                Event::Start(Tag::Heading {
                    level,
                    id,
                    classes,
                    mut attrs,
                }) => {
                    attrs.retain(|(name, _)| ATTRIBUTES.contains(&&**name));
                    Event::Start(Tag::Heading {
                        level,
                        id,
                        classes,
                        attrs,
                    })
                }
                e => e,
            }
        });
        push_html(&mut self.inner, escaped);
    }

    /// Convert into the inner [`String`].
    pub fn into_inner(self) -> String {
        self.inner
    }
}

impl From<Html> for String {
    fn from(html: Html) -> Self {
        html.inner
    }
}

impl AsRef<str> for Html {
    fn as_ref(&self) -> &str {
        self.deref()
    }
}

impl std::borrow::Borrow<str> for Html {
    fn borrow(&self) -> &str {
        self.as_ref()
    }
}

impl std::ops::Deref for Html {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<'a> FromIterator<pulldown_cmark::Event<'a>> for Html {
    fn from_iter<T: IntoIterator<Item = pulldown_cmark::Event<'a>>>(
        iter: T,
    ) -> Self {
        let mut html = Html {
            inner: String::new(),
        };
        html.extend(iter);
        html
    }
}

/// A trait for types that can be converted to HTML. This generally does not
/// need to be implemented directly, as it is already implemented for types
/// that implement [`ToMarkdown`].
///
/// # Note
/// - [`html`](Self::html) and [`html_verbose`](Self::html_verbose) enable
///   [`attrs`](Options::attrs). [`html_custom`](Self::html_custom) leaves them
///   as given.
pub trait ToHtml: ToMarkdown {
    /// Render the type to an HTML string.
    fn html(&self) -> Html {
        let mut opts = DEFAULT_OPTIONS;
        opts.attrs = true;
        self.html_custom(opts)
    }

    /// Render the type to an HTML string with [`VERBOSE_OPTIONS`].
    fn html_verbose(&self) -> Html {
        self.html_custom(VERBOSE_OPTIONS)
    }

    /// Render the type to an HTML string with custom [`Options`], but for
    /// [`verbatim`](Options::verbatim), which is ignored.
    fn html_custom(&self, options: Options) -> Html {
        // Verbatim text would pass through as raw HTML: never here
        let options = Options {
            verbatim: false,
            ..options
        };
        self.markdown_events_custom(options).collect()
    }
}

impl<T> ToHtml for T where T: ToMarkdown {}

#[cfg(test)]
mod tests {
    use std::borrow::Borrow;

    use serde_json::json;

    use crate::{
        prompt::{Message, message::Role},
        tool::{self, CustomMethodDef},
    };

    use super::*;

    #[test]
    fn test_message_html() {
        let message = Message::new(Role::User, "Hello, **world**!");

        assert_eq!(
            message.html().as_ref(),
            "<h3 role=\"user\">User</h3>\n<p>Hello, <strong>world</strong>!</p>\n",
        );

        let opts = Options::default().with_attrs();

        assert_eq!(
            message.html_custom(opts).as_ref(),
            "<h3 role=\"user\">User</h3>\n<p>Hello, <strong>world</strong>!</p>\n",
        );
    }

    /// HTML never takes text verbatim: it would pass as raw HTML
    #[test]
    fn html_ignores_verbatim() {
        let content: crate::prompt::message::Content = "<b>hi</b>".into();
        let html = content.html_custom(Options::default().verbatim());
        assert!(!html.contains("<b>hi</b>"), "{html}");
    }

    #[test]
    fn test_prompt_html() {
        let prompt = crate::prompt::Prompt {
            system: Some("Do stuff the user says.".into()),
            tools: Some(vec![crate::tool::MethodDef::Custom(
                CustomMethodDef {
                    name: "python".into(),
                    description: "Run a Python script.".into(),
                    schema: json!({
                        "type": "object",
                        "properties": {
                            "script": {
                                "type": "string",
                                "description": "Python script to run.",
                            },
                        },
                        "required": ["script"],
                    }),
                    cache_control: None,
                    strict: None,
                    defer_loading: None,
                    eager_input_streaming: None,
                    input_examples: None,
                    allowed_callers: None,
                },
            )]),
            messages: vec![
                Message::new(Role::User, "Run a hello world python program."),
                tool::Use::new(
                    "python",
                    json!({
                        "script": "print('Hello, world!')",
                    }),
                )
                .with_id("id")
                .into(),
                tool::Result::new(
                    "id",
                    json!({
                        "stdout": "Hello, world!\n",
                    })
                    .to_string(),
                )
                .into(),
                Message::new(Role::Assistant, "It is done!"),
            ],
            ..Default::default()
        };

        assert_eq!(
            prompt.html().as_ref(),
            "<h3 role=\"user\">User</h3>\n<p>Run a hello world python program.</p>\n<h3 role=\"assistant\">Assistant</h3>\n<p>It is done!</p>\n",
        );

        let opts = Options {
            attrs: true,
            ..Default::default()
        };

        assert_eq!(
            prompt.html_custom(opts).as_ref(),
            "<h3 role=\"user\">User</h3>\n<p>Run a hello world python program.</p>\n<h3 role=\"assistant\">Assistant</h3>\n<p>It is done!</p>\n",
        );

        assert_eq!(
            prompt.html_verbose().as_ref(),
            "<h3 role=\"system\">System</h3>\n<p>Do stuff the user says.</p>\n<h3 role=\"user\">User</h3>\n<p>Run a hello world python program.</p>\n<h3 role=\"assistant\">Assistant</h3>\n<pre><code class=\"language-json\">{\"type\":\"tool_use\",\"id\":\"id\",\"name\":\"python\",\"input\":{\"script\":\"print('Hello, world!')\"}}</code></pre>\n<h3 role=\"tool\">Tool</h3>\n<pre><code class=\"language-json\">{\"type\":\"tool_result\",\"tool_use_id\":\"id\",\"content\":[{\"type\":\"text\",\"text\":\"{\\\"stdout\\\":\\\"Hello, world!\\\\n\\\"}\"}],\"is_error\":false}</code></pre>\n<h3 role=\"assistant\">Assistant</h3>\n<p>It is done!</p>\n",
        )
    }

    #[test]
    fn test_html_from_events() {
        let events = vec![
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Paragraph),
            pulldown_cmark::Event::Text("Hello, world!".into()),
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Paragraph),
        ];

        let html = Html::from_events(events.into_iter());
        assert_eq!(html.as_ref(), "<p>Hello, world!</p>\n");
    }

    #[test]
    fn test_html_extend() {
        let mut html = Html {
            inner: String::new(),
        };

        let events = vec![
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Paragraph),
            pulldown_cmark::Event::Text("Hello, world!".into()),
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Paragraph),
        ];

        html.extend(events);
        assert_eq!(html.as_ref(), "<p>Hello, world!</p>\n");
    }

    #[test]
    fn test_html_from_iter() {
        let events = vec![
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Paragraph),
            pulldown_cmark::Event::Text("Hello, world!".into()),
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Paragraph),
        ];

        let html: Html = events.into_iter().collect();
        assert_eq!(html.as_ref(), "<p>Hello, world!</p>\n");
    }

    #[test]
    fn test_to_html() {
        let message = Message::new(Role::User, "Hello, **world**!");

        assert_eq!(
            message.html().as_ref(),
            "<h3 role=\"user\">User</h3>\n<p>Hello, <strong>world</strong>!</p>\n",
        );

        assert_eq!(
            message.html_verbose().as_ref(),
            "<h3 role=\"user\">User</h3>\n<p>Hello, <strong>world</strong>!</p>\n",
        );

        assert_eq!(
            message
                .html_custom(Options {
                    attrs: true,
                    ..Default::default()
                })
                .as_ref(),
            // `attrs` are always enabled for HTML rendering
            "<h3 role=\"user\">User</h3>\n<p>Hello, <strong>world</strong>!</p>\n",
        );
    }

    #[test]
    fn test_borrow() {
        let message = Message::new(Role::User, "Hello, **world**!");

        let html: Html = message.html();
        let borrowed: &str = html.borrow();
        assert_eq!(borrowed, html.as_ref());
    }

    #[test]
    fn test_into_string() {
        let message = Message::new(Role::User, "Hello, **world**!");

        let html: Html = message.html();
        let string: String = html.into();
        assert_eq!(
            string,
            "<h3 role=\"user\">User</h3>\n<p>Hello, <strong>world</strong>!</p>\n"
        );
    }

    /// Text is escaped once: `push_html` does it, so doing it here too shows
    /// the reader `&lt;` for `<`.
    #[test]
    fn text_is_escaped_once() {
        use pulldown_cmark::{Event, Options as Inner};

        let html = |text: &str| -> Html {
            let inner = Inner::ENABLE_MATH | Inner::ENABLE_FOOTNOTES;
            let options = Options::from(inner);
            crate::prompt::message::Content::from(text).html_custom(options)
        };
        for (text, expected) in [
            ("a < b && c", "<p>a &lt; b &amp;&amp; c</p>\n"),
            ("`x < y`", "<p><code>x &lt; y</code></p>\n"),
            ("```\na<b>\n```", "<pre><code>a&lt;b&gt;\n</code></pre>\n"),
            (
                "$x < y$",
                "<p><span class=\"math math-inline\">x &lt; y</span></p>\n",
            ),
            (
                "$$x < y$$",
                "<p><span class=\"math math-display\">x &lt; y</span></p>\n",
            ),
        ] {
            assert_eq!(html(text).as_ref(), expected, "{text}");
        }

        let footnote = Event::FootnoteReference("a&b".into());
        assert_eq!(
            Html::from_events([footnote].into_iter()).as_ref(),
            "<sup class=\"footnote-reference\"><a href=\"#a&amp;b\">1</a></sup>",
        );
    }

    /// A reply's link can't run a script, however the scheme is written.
    #[test]
    fn script_urls_are_blocked() {
        use pulldown_cmark::{Event, LinkType, Tag};

        for text in [
            "[click](javascript:alert(1))",
            "[click](JavaScript:alert(1))",
            "[click](java&Tab;script:alert(1))",
            "[click](&#1;javascript:alert(1))",
            "<javascript:alert(1)>",
            "[click][a]\n\n[a]: vbscript:alert(1)",
            "[click](data:text/html,<script>alert(1)</script>)",
            "[click](data:image/svg+xml;base64,AAAA)",
            "[click](file:///etc/passwd)",
            "![image](javascript:alert(1))",
        ] {
            let html = Message::new(Role::Assistant, text).html();
            assert!(html.contains(&format!("=\"{BLOCKED}\"")), "{html}");
        }

        for (text, url) in [
            (
                "[a](https://example.com/?a=1:2)",
                "https://example.com/?a=1:2",
            ),
            ("[a](HTTP://example.com)", "HTTP://example.com"),
            ("[a](/docs/a:b#c)", "/docs/a:b#c"),
            ("[a](#javascript:x)", "#javascript:x"),
            ("[a](mailto:a@example.com)", "mailto:a@example.com"),
            ("<a@example.com>", "mailto:a@example.com"),
            ("[a](zed://file)", "zed://file"),
            (
                "![a](data:image/png;base64,AAAA)",
                "data:image/png;base64,AAAA",
            ),
        ] {
            let html = Message::new(Role::Assistant, text).html();
            assert!(html.contains(&format!("=\"{url}\"")), "{html}");
        }

        // Not only what the parser makes: any event.
        let link = Event::Start(Tag::Link {
            link_type: LinkType::Inline,
            dest_url: "java\nscript:alert(1)".into(),
            title: "".into(),
            id: "".into(),
        });
        assert_eq!(
            Html::from_events([link].into_iter()).as_ref(),
            format!("<a href=\"{BLOCKED}\">"),
        );
    }

    /// Nor can a heading's attributes, if the caller parses them.
    #[test]
    fn heading_attributes_are_from_a_list() {
        let inner = pulldown_cmark::Options::ENABLE_HEADING_ATTRIBUTES;
        for attribute in [
            "onclick=alert(1)",
            "OnFocus=alert(1)",
            // HTML ends a name at each of these, and the rest is another
            "a/onclick=alert(1)",
            "/onmouseover=alert(1)",
            "a\u{c}onclick=alert(1)",
            "a\"onclick=alert(1)",
            "style=background:url(//evil.example)",
            "data-hx-get=//evil.example",
        ] {
            let content: crate::prompt::message::Content =
                format!("# Hi {{{attribute} lang=en #a .b}}").into();
            assert_eq!(
                content.html_custom(inner.into()).as_ref(),
                "<h1 id=\"a\" class=\"b\" lang=\"en\">Hi</h1>\n",
                "{attribute}"
            );
        }
    }

    #[test]
    fn test_escaping() {
        use pulldown_cmark::{Event, HeadingLevel::H3, Tag, TagEnd};

        let message = Message::new(
            Role::Assistant,
            "bla bla<script>alert('XSS')</script>bla bla",
        );

        assert_eq!(
            message.html().as_ref(),
            "<h3 role=\"assistant\">Assistant</h3>\n<p>bla bla&lt;script&gt;alert('XSS')&lt;/script&gt;bla bla</p>\n",
        );

        let message =
            Message::new(Role::Assistant, "<script>alert('XSS')</script>");

        assert_eq!(
            message.html_verbose().as_ref(),
            // In the case where a content block is entirely code, it is
            // rendered as a code block. This is mostly done because of how
            // markdown is parsed and we're lazy, but also it's nice behavior.
            "<h3 role=\"assistant\">Assistant</h3>\n<pre><code class=\"language-html\">&lt;script&gt;alert('XSS')&lt;/script&gt;</code></pre>\n",
        );

        // Test escaping of attributes
        let bad_attrs = vec![
            Event::Start(Tag::Heading {
                level: H3,
                id: None,
                classes: vec![],
                attrs: vec![
                    (r#"<p>badkey</p>"#.into(), Some("value".into())),
                    (
                        "title".into(),
                        Some(r#""sneaky"><script>badvalue</script>"#.into()),
                    ),
                ],
            }),
            Event::Text("Hello, world!".into()),
            Event::End(TagEnd::Heading(H3)),
        ];

        let html = Html::from_events(bad_attrs.into_iter());
        assert_eq!(
            html.as_ref(),
            r#"<h3 title="&quot;sneaky&quot;&gt;&lt;script&gt;badvalue&lt;/script&gt;">Hello, world!</h3>
"#
        );
    }
}
