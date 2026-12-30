//! What a model wrote, as Markdown and as HTML. The HTML is read as a browser
//! would: nothing in it runs a script, whatever the model wrote.
#![no_main]
use html5gum::{Token, Tokenizer};
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::{
    Prompt,
    cot::Thinkable,
    html::{Html, Options, ToHtml, VERBOSE_OPTIONS},
    markdown::ToMarkdown,
    prompt::{Message, message::Role},
};

/// The elements Markdown makes.
const ELEMENTS: &[&str] = &[
    "a",
    "blockquote",
    "br",
    "code",
    "dd",
    "del",
    "div",
    "dl",
    "dt",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "img",
    "input",
    "li",
    "ol",
    "p",
    "pre",
    "span",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "th",
    "thead",
    "tr",
    "ul",
];

/// And the attributes. A list of the good ones: none runs a script.
const ATTRIBUTES: &[&str] = &[
    "alt", "checked", "class", "dir", "disabled", "href", "id", "lang", "role",
    "src", "start", "style", "title", "type",
];

/// Whether a browser that follows `url` stays on the web.
fn is_safe(url: &str) -> bool {
    match url::Url::parse(url) {
        Ok(url) => match url.scheme() {
            "javascript" | "vbscript" | "file" => false,
            "data" => ["image/png", "image/gif", "image/jpeg", "image/webp"]
                .iter()
                .any(|image| url.path().starts_with(image)),
            _ => true,
        },
        // Relative, or nowhere
        Err(_) => true,
    }
}

fn check(html: &Html) {
    for token in Tokenizer::new(html.as_ref()).flatten() {
        let tag = match token {
            Token::StartTag(tag) => tag,
            // An error is a control character, say: a browser reads on
            Token::EndTag(_) | Token::String(_) | Token::Error(_) => continue,
            other => panic!("{other:?} in {html}"),
        };
        let name = String::from_utf8_lossy(&tag.name);
        assert!(ELEMENTS.contains(&&*name), "<{name}> in {html}");
        for (name, value) in &tag.attributes {
            let name = String::from_utf8_lossy(name).to_lowercase();
            let value = String::from_utf8_lossy(value);
            assert!(ATTRIBUTES.contains(&&*name), "{name} in {html}");
            let is_safe = match &*name {
                "href" | "src" => is_safe(&value),
                // A table cell's
                "style" => value.starts_with("text-align: "),
                _ => true,
            };
            assert!(is_safe, "{name}={value} in {html}");
        }
    }
}

fn render<T: ToMarkdown>(what: &T, options: Options) {
    for options in [options, VERBOSE_OPTIONS, Options::transcript()] {
        check(&what.html_custom(options));
        let markdown = what.markdown_custom(options);
        assert!(markdown.is_ok(), "{markdown:?}", markdown = markdown.err());
    }
}

fuzz_target!(|input: (u16, &str)| {
    let (bits, text) = input;
    // Any of the parser's extensions: a caller can turn them on
    let mut options = Options::default();
    options.inner =
        misanthropic::exports::pulldown_cmark::Options::from_bits_truncate(
            u32::from(bits),
        );
    // Always: they are the way in for a name of the model's own
    options.inner |=
        misanthropic::exports::pulldown_cmark::Options::ENABLE_HEADING_ATTRIBUTES;
    options.attrs = true;

    let mut lines = text.lines().peekable();
    if let Some(prompt) = lines
        .peek()
        .and_then(|line| serde_json::from_str::<Prompt>(line).ok())
    {
        return render(&prompt, options);
    }
    if let Ok(message) = serde_json::from_str::<Message>(text) {
        return render(&message, options);
    }
    let message = Message::new(Role::Assistant, text.to_owned());
    render(&message, options);
    for piece in message.thoughts_and_speech() {
        render(&piece, options);
    }
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 2)
});
