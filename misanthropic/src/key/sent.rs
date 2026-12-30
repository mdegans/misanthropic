//! [`Sent`]: the secrets of a request, to keep them out of what is shown of the
//! answer. No API needs to quote them, but a proxy that shows what it got does.
#![deny(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::unwrap_used
)] // What it reads comes from servers and proxies: nothing here may panic
use std::{borrow::Cow, collections::HashSet, sync::Arc};

use zeroize::Zeroizing;

use super::Key;
use crate::utils::{REDACTED, redact};

/// How many characters in a row, of a token and of a text, are a quote of it. A
/// shorter token is not looked for: "no" or "test" would take half the text
/// with it.
const RUN: usize = 8;

/// The same for a part of a URL. It can have words in it, which a message can
/// too, but seldom so many in a row.
#[cfg(feature = "client")]
const URL_RUN: usize = 16;

/// The longest text that is searched. It takes some twenty times as much memory
/// meanwhile, and a server can make an event of hundreds of megabytes.
const SEARCHED: usize = 16 * 1024 * 1024;

/// How many times over a text can be escaped and still be read.
const DEPTH: usize = 8;

/// A secret, and how many characters of it in a row are a quote.
pub(crate) struct Secret {
    text: Zeroizing<String>,
    run: usize,
}

impl Secret {
    /// A token or a password.
    pub(crate) fn token(text: &str) -> Self {
        Self {
            text: Zeroizing::new(text.into()),
            run: RUN,
        }
    }

    /// What can be a secret in a `url`:
    ///
    /// - the user name and the password;
    /// - each value of the query;
    /// - each part of the path, but for one of only small letters, `-`, `_`
    ///   and `.`, which is words: `messages-endpoint`.
    ///
    /// But for the password, one shorter than [`URL_RUN`] is not looked for.
    /// The host never is: errors have to name it.
    #[cfg(feature = "client")]
    pub(crate) fn in_url(url: &str) -> Vec<Self> {
        let is_words = |part: &str| {
            let word = |b: u8| b.is_ascii_lowercase() || b"-_.".contains(&b);
            part.bytes().all(word)
        };
        // As it is written, or as a server that read it has it.
        let part = |part: &str| {
            // As the value of a pair, for a `=` in it to stay.
            let pair = format!("={part}");
            let read = url::form_urlencoded::parse(pair.as_bytes())
                .next()
                .map(|(_, read)| read.into_owned())
                .filter(|read| read != part);
            [Some(part.to_owned()), read]
                .into_iter()
                .flatten()
                .map(|text| Self {
                    text: Zeroizing::new(text),
                    run: URL_RUN,
                })
        };

        let (url, _fragment) = url.split_once('#').unwrap_or((url, ""));
        let (url, query) = url.split_once('?').unwrap_or((url, ""));
        let url = url.split_once("://").map_or(url, |(_, rest)| rest);
        let (host, path) = url.split_once('/').unwrap_or((url, ""));
        let (login, _host) = host.rsplit_once('@').unwrap_or(("", host));
        let (user, password) = login.split_once(':').unwrap_or((login, ""));
        let values = query.split('&').map(|pair| {
            // One without a name can be a key too.
            pair.split_once('=').map_or(pair, |(_, value)| value)
        });
        path.split('/')
            .filter(|part| !is_words(part))
            .chain(values)
            .chain([user])
            .flat_map(part)
            .chain([Self::token(password)])
            .filter(|secret| secret.text.chars().count() >= secret.run)
            .collect()
    }
}

/// The secrets in a request, but for the credential.
#[derive(Clone, Default)]
pub(crate) struct Secrets(Arc<[Secret]>);

impl FromIterator<Secret> for Secrets {
    fn from_iter<I: IntoIterator<Item = Secret>>(secrets: I) -> Self {
        Self(secrets.into_iter().collect())
    }
}

#[cfg(feature = "client")]
impl Secrets {
    /// These and `more`.
    pub(crate) fn and(self, more: impl IntoIterator<Item = Secret>) -> Self {
        let copy = |secret: &Secret| Secret {
            text: secret.text.clone(),
            run: secret.run,
        };
        let mut more = more.into_iter().peekable();
        match more.peek() {
            None => self,
            Some(_) => self.0.iter().map(copy).chain(more).collect(),
        }
    }
}

/// What a response was the answer to: the credential and the other secrets that
/// were sent, so that a text which quotes one is not shown or logged.
#[derive(Clone, Default)]
pub(crate) struct Sent {
    key: Option<Arc<Key>>,
    secrets: Secrets,
}

impl Sent {
    /// What stands in for a text that quotes the credential, or an id that
    /// quotes a secret.
    pub(crate) const QUOTED: &str = "[left out: it quotes a secret]";

    /// The `key` that is sent, and the `secrets` in the body.
    #[cfg(feature = "client")]
    pub(crate) fn new(key: Arc<Key>, secrets: Secrets) -> Self {
        Self {
            key: Some(key),
            secrets,
        }
    }

    /// Whether `text` quotes any of them: [`RUN`] characters in a row, in any
    /// case, but for the public start of the credential (`sk-ant-api03-`), which
    /// a message may name.
    pub(crate) fn is_in(&self, text: &str) -> bool {
        matches!(self.shown(text), Cow::Owned(_))
    }

    /// `text` without them: [`QUOTED`](Self::QUOTED) for all of it if it quotes
    /// the credential, and else [`REDACTED`] for each other secret, or as much
    /// of one as there is. Owned if it is not the same.
    ///
    /// They are found by their value, whatever they are called and however the
    /// text around them is quoted, escaped for JSON or HTML too.
    pub(crate) fn shown<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.key.is_none() && self.secrets.0.is_empty() {
            return text.into();
        }
        if text.len() > SEARCHED {
            return format!(
                "[left out: {} bytes, too many to look for secrets in]",
                text.len()
            )
            .into();
        }
        let text = Text::read(text);
        let key = self.key.as_ref().map(|key| {
            let key = Zeroizing::new(
                String::from_utf8_lossy(key.read()).into_owned(),
            );
            Secret::token(without_kind(&key))
        });
        if text.without(key.iter()).is_some() {
            return Self::QUOTED.to_owned().into();
        }
        match text.without(self.secrets.0.iter()) {
            Some(shown) => shown.into(),
            None => text.source.into(),
        }
    }

    /// `text`, which can be JSON or quote some, as it is [`shown`](Self::shown),
    /// and without the secrets that [`redact`] knows by their names. Those of
    /// others go too, and the ones too short to be looked for. Every line that
    /// logs an answer goes through this, and every error that quotes one.
    pub(crate) fn redacted(&self, text: &str) -> String {
        redact(&self.shown(text))
    }

    /// `error`, that an answer is not what it should be: [`serde_json`] quotes
    /// the string it did not expect.
    pub(crate) fn parse_error(
        &self,
        error: serde_json::Error,
    ) -> serde_json::Error {
        let text = error.to_string();
        let shown = self.redacted(&text);
        match shown == text {
            true => error,
            false => serde::de::Error::custom(shown),
        }
    }
}

/// `key` from after its public start, such as `sk-ant-api03-`.
fn without_kind(key: &str) -> &str {
    key.strip_prefix("sk-ant-")
        .and_then(|rest| rest.split_once('-'))
        .map_or(key, |(_kind, rest)| rest)
}

/// A text, and what it reads as without its escapes.
struct Text<'a> {
    source: &'a str,
    /// Each character, and how many bytes of the `source` stand for it.
    chars: Vec<(char, usize)>,
}

impl<'a> Text<'a> {
    fn read(source: &'a str) -> Self {
        let mut chars: Vec<_> =
            source.chars().map(|c| (c, c.len_utf8())).collect();
        for _ in 0..DEPTH {
            let read = unescape(&chars);
            if read.len() == chars.len() {
                break;
            }
            chars = read;
        }
        Self { source, chars }
    }

    /// The source with [`REDACTED`] in place of every run of characters, as
    /// long as each secret has it or longer, that any of the `secrets` has too.
    /// `None` if there are none.
    fn without<'s>(
        &self,
        secrets: impl Iterator<Item = &'s Secret>,
    ) -> Option<String> {
        let secrets: Vec<(Zeroizing<Vec<char>>, usize)> = secrets
            .map(|Secret { text, run }| {
                let text = text.chars().map(|c| c.to_ascii_lowercase());
                (Zeroizing::new(text.collect()), *run)
            })
            .collect();
        let runs: HashSet<&[char]> = secrets
            .iter()
            .flat_map(|(text, run)| text.windows(*run))
            .collect();
        let lengths: HashSet<usize> =
            runs.iter().map(|run| run.len()).collect();
        if runs.is_empty() {
            return None;
        }

        let text: Vec<char> = self
            .chars
            .iter()
            .map(|(c, _)| c.to_ascii_lowercase())
            .collect();
        // How long the run is that starts at each, if one does.
        let starts = (0..text.len()).map(|at| {
            let run = |len: &usize| text.get(at..at.checked_add(*len)?);
            lengths
                .iter()
                .filter(|len| run(len).is_some_and(|run| runs.contains(run)))
                .max()
        });

        let mut out = String::with_capacity(self.source.len());
        let mut rest = self.source;
        let mut found = false;
        // How many characters are left of the last run that started.
        let mut left = 0_usize;
        for ((_, len), starts) in self.chars.iter().zip(starts) {
            let (this, after) =
                rest.split_at_checked(*len).unwrap_or((rest, ""));
            rest = after;
            if let Some(run) = starts {
                if left == 0 {
                    out.push_str(REDACTED);
                }
                left = left.max(*run);
                found = true;
            }
            if left == 0 {
                out.push_str(this);
            }
            left = left.saturating_sub(1);
        }
        found.then_some(out)
    }
}

/// `chars` with each escape, JSON's or HTML's, as the character it stands for.
/// Any text is taken: what is no escape stays as it is, but that a backslash
/// goes, whatever it is before.
fn unescape(chars: &[(char, usize)]) -> Vec<(char, usize)> {
    let mut out = Vec::with_capacity(chars.len());
    let mut rest = chars;
    while let Some(((char, len), after)) = rest.split_first() {
        let escape = match char {
            '\\' => backslash(after),
            '&' => entity(after),
            _ => None,
        };
        let (char, taken) = escape.unwrap_or((*char, 0));
        let (code, after) =
            after.split_at_checked(taken).unwrap_or((after, &[]));
        let len = code
            .iter()
            .fold(*len, |sum, (_, len)| sum.saturating_add(*len));
        out.push((char, len));
        rest = after;
    }
    out
}

/// The character that a backslash and `code` stand for, and how much of the
/// code that takes. A line break is only an `n` here: it is in no secret.
fn backslash(code: &[(char, usize)]) -> Option<(char, usize)> {
    let hex = || {
        let [('u', _), hex @ ..] = code else {
            return None;
        };
        let hex: String = hex.get(..4)?.iter().map(|(c, _)| *c).collect();
        let char = char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?;
        Some((char, 5))
    };
    hex().or_else(|| Some((code.first()?.0, 1)))
}

/// The same for an `&`.
fn entity(code: &[(char, usize)]) -> Option<(char, usize)> {
    /// The longest there is, `#x10ffff;`, and some zeros.
    const LONGEST: usize = 12;

    let end = code.iter().take(LONGEST).position(|(c, _)| *c == ';')?;
    let name: String = code.iter().take(end).map(|(c, _)| *c).collect();
    let char = match name.as_str() {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let number = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(number.ok()?)?
        }
    };
    Some((char, end.saturating_add(1)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // A test that panics has failed
mod tests {
    use super::*;

    /// Made up, with every character that something escapes.
    const TOKEN: &str = "mcp/S3cret+9f8e7d6c==";

    fn sent(secrets: &[&str]) -> Sent {
        Sent {
            key: None,
            secrets: secrets.iter().map(|s| Secret::token(s)).collect(),
        }
    }

    #[test]
    fn a_text_that_quotes_the_credential_is_left_out() {
        let key = Key::bearer("sk-ant-oat01-Abc_Def-Ghi123456789".into());
        let sent = Sent {
            key: Some(Arc::new(key.unwrap())),
            ..Default::default()
        };
        // JSON may write any character by its number.
        let number = |b: u8| format!("{}u{b:04x}", '\\');
        let numbers: String = "Abc_Def-".bytes().map(number).collect();
        for quotes in [
            "got sk-ant-oat01-Abc_Def-Ghi123456789!",
            "sk-ant-oat01-Abc_Def-",
            "...ABC_DEF-...",
            &format!("{}bc_Def-", number(b'A')),
            &numbers,
            "Abc&#95;Def&#x2d;",
        ] {
            assert_eq!(sent.shown(quotes), Sent::QUOTED, "{quotes}");
            assert!(sent.is_in(quotes));
        }
        for other in [
            "an access token starts with `sk-ant-oat01-`",
            "sk-ant-oat01-Abc_Def",
            "",
            r"\",
            r"\u",
            r"\u00é",
            // Half a character.
            &format!("{}ud800", '\\'),
            "&",
            "&;",
            "&#;",
            "&#x110000;",
            "&#99999999999;",
        ] {
            assert_eq!(sent.shown(other), other);
        }
        assert!(!Sent::default().is_in("sk-ant-oat01-Abc_Def-"));
    }

    /// Only the token goes, whatever is around it and however it is escaped.
    #[test]
    fn a_secret_is_found_by_its_value() {
        let sent = sent(&[TOKEN]);
        let json = |text: &str| serde_json::to_string(text).unwrap();
        let slashes = |text: &str| text.replace('/', r"\/");
        let html = |text: &str| {
            text.replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('/', "&#x2F;")
                .replace('=', "&#61;")
        };
        for text in [
            format!("{TOKEN} é"),
            format!("é{TOKEN}"),
            format!("{{'authorization_token': '{TOKEN}', 'é': 1}}"),
            format!("Bearer {}", TOKEN.to_uppercase()),
            slashes(&format!("[{TOKEN}, {TOKEN}]")),
            html(&format!("<pre>{{\"a\": \"{TOKEN}\"}}</pre>")),
            html(&html(&format!("\"{TOKEN}\""))),
            json(&slashes(&json(&slashes(&format!("é \"{TOKEN}\""))))),
            json(&html(&json(TOKEN))),
        ] {
            let shown = sent.shown(&text);
            assert!(sent.is_in(&text));
            let read = Text::read(&shown).chars;
            let read: String = read.iter().map(|(c, _)| c).collect();
            assert!(read.contains(REDACTED), "{text}: {read}");
            for run in ["mcp", "s3c", "9f8", "d6c", "=="] {
                assert!(!read.to_lowercase().contains(run), "{text}: {read}");
            }
            assert_eq!(text.contains('é'), shown.contains('é'), "{shown}");
        }
        assert_eq!(
            sent.shown(&format!("é'{TOKEN}'\\n é {TOKEN}{TOKEN}.")),
            "é'[REDACTED]'\\n é [REDACTED][REDACTED]."
        );
        // Cut off, at either end.
        assert_eq!(sent.shown("x mcp/S3cret+9"), "x [REDACTED]");
        assert_eq!(sent.shown("9f8e7d6c== x"), "[REDACTED] x");
        for other in ["", "mcp/S3c", "mcp", "S3cret and 9f8e7d", r"a\/b &amp;"]
        {
            assert!(
                matches!(sent.shown(other), Cow::Borrowed(s) if s == other)
            );
        }
    }

    /// The entities that no character of [`TOKEN`] needs.
    #[test]
    fn a_secret_is_found_in_escaped_html() {
        let sent = sent(&["a<b>c'd&e0123"]);
        let html = "x a&lt;b&gt;c&apos;d&amp;e0123 y";
        assert_eq!(sent.shown(html), "x [REDACTED] y");
    }

    /// A short one would take much of the text with it, so it goes only by its
    /// name.
    #[test]
    fn a_short_secret_is_not_looked_for() {
        let short = sent(&["no", "1234567", ""]);
        for text in ["no, not now: 1234567", ""] {
            assert_eq!(short.shown(text), text);
        }
        assert_eq!(
            short.redacted(r#"no {"authorization_token":"no"}"#),
            r#"no {"authorization_token":"[REDACTED]"}"#
        );
        assert_eq!(sent(&["12345678"]).shown("a 12345678"), "a [REDACTED]");
    }

    /// Only what can be a secret, and words that a message can have too stay.
    #[cfg(feature = "client")]
    #[test]
    fn a_url_has_secrets_and_words() {
        let sent = |url: &str| Sent {
            key: None,
            secrets: Secret::in_url(url).into_iter().collect(),
        };
        for (url, text) in [
            (
                "https://mcp.example.com/messages-endpoint-v1",
                "messages.3.content.0: tool_use ids must be unique",
            ),
            (
                "https://gitmcp.io/modelcontextprotocol/x",
                "unsupported modelcontextprotocol version",
            ),
            (
                "https://MCP.Example-Requests.com:8443/mcp",
                "mcp.example-requests.com: too many requests",
            ),
            (
                "https://s3cr3tsub0123456789.example.com?k=shortsecret1",
                "no s3cr3tsub0123456789.example.com?k=shortsecret1",
            ),
            ("https://a.example", ""),
            ("", "a"),
        ] {
            assert_eq!(sent(url).shown(text), text, "{url}");
        }

        for (url, text, shown) in [
            (
                "https://mcp.example.com/s/Zk3v9Qx7Lm2Tr8Wb/mcp",
                "GET /s/Zk3v9Qx7Lm2Tr8Wb/mcp",
                "GET /s/[REDACTED]/mcp",
            ),
            (
                "https://a.example/mcp?a=b&key=all-of-it-is-words#x",
                "?a=b&key=all-of-it-is-words",
                "?a=b&key=[REDACTED]",
            ),
            (
                "https://a.example?0123456789abcdef",
                "0123456789ABCDEF",
                "[REDACTED]",
            ),
            (
                "https://a.example/?k=a%2Fb%2Fc%2Fd%2Fe%2Ff%2Fgh",
                "a%2Fb%2Fc%2Fd%2Fe%2Ff%2Fgh",
                "[REDACTED]",
            ),
            (
                "https://a.example/?k=0123%2F4567%2F89abcdef",
                "0123/4567/89abcdef",
                "[REDACTED]",
            ),
            // Not a run of 16, of this part.
            (
                "https://a.example/0123456789abcdefgh",
                "0123456789abcde 0123456789abcdef",
                "0123456789abcde [REDACTED]",
            ),
            (
                "https://me:passw0rd@a.example/mcp",
                "me:passw0rd@a.example",
                "me:[REDACTED]@a.example",
            ),
        ] {
            assert_eq!(sent(url).shown(text), shown, "{url}");
        }
    }

    #[test]
    fn a_text_too_long_to_search_says_so() {
        let text = "x".repeat(SEARCHED + 1);
        let shown = sent(&[TOKEN]).shown(&text).into_owned();
        assert!(shown.contains("16777217 bytes, too many"), "{shown}");
        assert_eq!(Sent::default().shown(&text), text);
        let text = "x".repeat(SEARCHED);
        assert_eq!(sent(&[TOKEN]).shown(&text), text);
    }

    #[test]
    fn a_parse_error_does_not_quote_a_secret() {
        let error = |json: &str| {
            let error = serde_json::from_str::<u8>(json).unwrap_err();
            sent(&[TOKEN]).parse_error(error)
        };
        assert_eq!(
            error(&format!("\"{TOKEN}\"")).to_string(),
            "invalid type: string \"[REDACTED]\", expected u8 at line 1 \
             column 23"
        );
        assert_eq!(
            error("true").to_string(),
            "invalid type: boolean `true`, expected u8 at line 1 column 4"
        );
    }
}
