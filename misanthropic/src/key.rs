//! [`Key`] is a wrapper around an Anthropic API key or access token: zeroized
//! on drop, redacted in [`Debug`](std::fmt::Debug) output. [`Token`] is the
//! same for a token that goes in the body of a request.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use zeroize::{ZeroizeOnDrop, Zeroizing};

/// The length of an Anthropic API key in bytes.
pub const LEN: usize = 108;

/// Why a value is not an API [`Key`]. It never quotes the value.
#[derive(Debug, thiserror::Error)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub enum InvalidKey {
    /// Not 108 bytes long.
    #[error("Invalid key length: {actual} (expected {LEN})")]
    Length {
        /// How long it is.
        actual: usize,
    },
    /// An access token (`sk-ant-oat…`), which the API takes in a header of
    /// its own.
    #[error(
        "This is an access token, not an API key: use `Client::bearer` or \
         `Key::bearer`"
    )]
    AccessToken,
    /// It has a byte no header can hold, like a line break.
    #[error(
        "Invalid key: it has a control character (does it end in a newline?)"
    )]
    Character,
}

/// Error for a [bearer](Key::bearer) token that is empty or has a character
/// no token has, like the newline at the end of a file.
#[derive(Debug, thiserror::Error)]
#[error(
    "Invalid access token: empty, or not made only of ASCII letters, digits \
     and `-._~+/=` (does it end in a newline?)"
)]
#[non_exhaustive]
pub struct InvalidToken;

/// Whether `bytes` are RFC 6750's `b64token`, as a JWT's are too.
pub(crate) fn is_token(bytes: &[u8]) -> bool {
    let valid = |b: &u8| b.is_ascii_alphanumeric() || b"-._~+/=".contains(b);
    !bytes.is_empty() && bytes.iter().all(valid)
}

/// Whether a run of `n` bytes of `secret` is in `text`, in any case.
pub(crate) fn shares(text: &str, secret: &[u8], n: usize) -> bool {
    let text = Zeroizing::new(text.to_ascii_lowercase());
    let secret = Zeroizing::new(secret.to_ascii_lowercase());
    let runs: std::collections::HashSet<&[u8]> = secret.windows(n).collect();
    text.as_bytes().windows(n).any(|run| runs.contains(run))
}

/// Whether there is a token anywhere in `text`, by its looks: a JWT (three
/// parts with dots between, the first two of at least 16 characters and the
/// first the start of a JSON object, or `eyJ` and 16 more), or an access token
/// or key of the API's. No JWT is shorter: `{"alg":"ES256"}` alone makes 20.
#[cfg(feature = "client")]
pub(crate) fn has_a_token(text: &str) -> bool {
    const LONG: usize = 16;

    let base64url = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
    let run = |text: &str| text.chars().take_while(|c| base64url(*c)).count();
    let three = text.split(|c| !base64url(c) && c != '.').any(|dotted| {
        let parts: Vec<_> = dotted.split('.').collect();
        parts.windows(3).any(|p| {
            p[0].len() >= LONG
                && p[1].len() >= LONG
                && !p[2].is_empty()
                && is_object(p[0])
        })
    });
    let after = |start| text.split(start).skip(1);
    three
        || after("eyJ").any(|rest| run(rest) >= LONG)
        || after("sk-ant-").any(|rest| run(rest) >= LONG)
}

/// Whether the base64url `text` is of a JSON object, by how it starts: a name
/// with dashes in it is all base64url too.
#[cfg(feature = "client")]
fn is_object(text: &str) -> bool {
    let sextet = |b: u8| match b {
        b'A'..=b'Z' => b - b'A',
        b'a'..=b'z' => b - b'a' + 26,
        b'0'..=b'9' => b - b'0' + 52,
        b'-' => 62,
        _ => 63,
    };
    text.as_bytes()
        .chunks(4)
        .filter(|four| four.len() == 4)
        .flat_map(|four| {
            let bits = four
                .iter()
                .fold(0, |bits, b| bits << 6 | u32::from(sextet(*b)));
            let [_, bytes @ ..] = bits.to_be_bytes();
            bytes
        })
        .find(|byte| !b" \t\r\n".contains(byte))
        == Some(b'{')
}

/// `text` with JSON's `\\u0041` and `\\/` as what they stand for, if it has
/// any. Any text is taken: a body that is no JSON, or is cut off.
fn unescape(text: &str) -> Option<Zeroizing<String>> {
    let mut rest = text;
    let mut out = Zeroizing::new(String::with_capacity(text.len()));
    while let Some((before, after)) = rest.split_once('\\') {
        out.push_str(before);
        let code = after
            .strip_prefix('u')
            .and_then(|code| u32::from_str_radix(code.get(..4)?, 16).ok())
            .and_then(char::from_u32);
        rest = match code {
            Some(char) => {
                out.push(char);
                &after[5..]
            }
            // The escaped character stays.
            None => after,
        };
    }
    out.push_str(rest);
    (out.len() < text.len()).then_some(out)
}

/// What a response was the answer to: the credential that was sent, so that a
/// text which quotes it is not shown or logged. No API needs to, but a proxy
/// that shows what it got does.
#[derive(Clone, Default)]
pub(crate) struct Sent(Option<Arc<Key>>);

impl Sent {
    /// What stands in for a text that quotes the credential.
    pub(crate) const QUOTED: &str = "[left out: it quotes the credential]";

    /// Whether `text` has any 8 characters in a row of the credential, but for
    /// the public start of it (`sk-ant-api03-`), which a message may name.
    pub(crate) fn is_in(&self, text: &str) -> bool {
        let Some(key) = &self.0 else {
            return false;
        };
        let key = key.read();
        let start = match key.strip_prefix(b"sk-ant-") {
            Some(rest) => {
                let kind = rest.iter().position(|b| *b == b'-');
                kind.map_or(0, |end| b"sk-ant-".len() + end + 1)
            }
            None => 0,
        };
        let secret = &key[start..];
        shares(text, secret, 8)
            || unescape(text).is_some_and(|text| shares(&text, secret, 8))
    }

    /// `text`, or [`QUOTED`](Self::QUOTED) for all of it.
    pub(crate) fn shown<'a>(&self, text: &'a str) -> &'a str {
        if self.is_in(text) { Self::QUOTED } else { text }
    }

    /// `text`, a body, for the log: [`shown`](Self::shown), and without the
    /// secrets that [`redact`](crate::utils::redact) knows by their names.
    /// Every line that logs an answer goes through this.
    #[cfg(feature = "log")]
    pub(crate) fn logged(&self, text: &str) -> String {
        crate::utils::redact(self.shown(text))
    }
}

impl From<Arc<Key>> for Sent {
    fn from(key: Arc<Key>) -> Self {
        Self(Some(key))
    }
}

/// Stores an Anthropic API key securely, or an [access token](Self::bearer).
/// It is zeroized on drop and its [`Debug`] output is redacted; use
/// [`Key::read`] to get at the bytes.
///
/// [`Debug`]: std::fmt::Debug
#[derive(ZeroizeOnDrop)]
pub struct Key {
    mem: Vec<u8>,
    #[zeroize(skip)]
    scheme: Scheme,
}

/// Which header a [`Key`] goes in. The API takes an access token in no other
/// than its own.
#[derive(Clone, Copy)]
enum Scheme {
    /// `x-api-key`
    ApiKey,
    /// `Authorization: Bearer`
    Bearer,
}

impl Key {
    /// The length of an Anthropic API key in bytes. An
    /// [access token](Self::bearer) can have any.
    pub const LEN: usize = LEN;

    /// An [access token] (`sk-ant-oat01-…`), sent as `Authorization: Bearer`
    /// where an API key goes in `x-api-key`. The token is zeroized if it is
    /// refused.
    ///
    /// Tokens are short-lived and this does not renew one: a
    /// [`credential::Source`] does, such as a [`Federation`].
    ///
    /// [`credential::Source`]: crate::credential::Source
    /// [`Federation`]: crate::Federation
    ///
    /// [access token]: <https://platform.claude.com/docs/en/manage-claude/authentication>
    pub fn bearer(token: String) -> Result<Self, InvalidToken> {
        let mut token = Zeroizing::new(token.into_bytes());
        if !is_token(&token) {
            return Err(InvalidToken);
        }
        Ok(Self {
            mem: std::mem::take(&mut *token),
            scheme: Scheme::Bearer,
        })
    }

    /// Read the key. The key is zeroized on drop.
    pub fn read(&self) -> &[u8] {
        &self.mem
    }

    /// Whether this is an access token, not an API key.
    #[cfg(feature = "client")]
    pub(crate) fn is_bearer(&self) -> bool {
        matches!(self.scheme, Scheme::Bearer)
    }

    /// The header that carries this credential, marked sensitive.
    #[cfg(feature = "client")]
    pub(crate) fn header(
        &self,
    ) -> (reqwest::header::HeaderName, reqwest::header::HeaderValue) {
        use reqwest::header::{AUTHORIZATION, HeaderName, HeaderValue};

        let (name, value) = match self.scheme {
            Scheme::ApiKey => (
                HeaderName::from_static("x-api-key"),
                HeaderValue::from_bytes(&self.mem),
            ),
            Scheme::Bearer => {
                let value = Zeroizing::new([b"Bearer ", &*self.mem].concat());
                (AUTHORIZATION, HeaderValue::from_bytes(&value))
            }
        };
        let mut value = value.unwrap();
        value.set_sensitive(true);
        (name, value)
    }
}

impl TryFrom<String> for Key {
    type Error = InvalidKey;

    /// Create a new key from a string securely. The string is zeroized with
    /// the key, or at once if it is refused.
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::try_from(s.into_bytes())
    }
}

impl TryFrom<Vec<u8>> for Key {
    type Error = InvalidKey;

    /// Create a new key from a `Vec<u8>` securely. The `Vec<u8>` is zeroized
    /// with the key, or at once if it is refused.
    fn try_from(v: Vec<u8>) -> Result<Self, Self::Error> {
        let mut v = Zeroizing::new(v);
        if v.starts_with(b"sk-ant-oat") {
            return Err(InvalidKey::AccessToken);
        }
        if v.len() != LEN {
            return Err(InvalidKey::Length { actual: v.len() });
        }
        // As `HeaderValue::from_bytes` has it.
        if v.iter().any(|b| b.is_ascii_control() && *b != b'\t') {
            return Err(InvalidKey::Character);
        }
        // Moved, not copied: there is no second copy to wipe.
        Ok(Key {
            mem: std::mem::take(&mut *v),
            scheme: Scheme::ApiKey,
        })
    }
}

impl std::fmt::Debug for Key {
    /// Prints `Key([REDACTED])`, never the key or its kind.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Key([REDACTED])")
    }
}

/// An OAuth bearer token for an MCP server
/// ([`McpServer::authorization_token`]), or an identity token to exchange
/// ([`IdentityToken`]). Like a [`Key`] it is zeroized on drop and
/// redacted in [`Debug`]; use [`Token::read`] to get at it.
///
/// Unlike a [`Key`] it is part of the request body, so it **serializes in the
/// clear**: see [`McpServer`] before saving a [`Prompt`] that has one.
///
/// [`McpServer`]: crate::tool::McpServer
/// [`McpServer::authorization_token`]: crate::tool::McpServer::authorization_token
/// [`Prompt`]: crate::Prompt
/// [`IdentityToken`]: crate::federation::IdentityToken
/// [`Debug`]: std::fmt::Debug
#[derive(Clone, ZeroizeOnDrop)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
pub struct Token(String);

impl Token {
    /// Read the token. It is zeroized on drop.
    pub fn read(&self) -> &str {
        &self.0
    }
}

/// Takes the [`String`] over without a copy. There is no `From<&str>`: a token
/// should not be a string literal.
impl From<String> for Token {
    fn from(token: String) -> Self {
        Self(token)
    }
}

impl std::fmt::Debug for Token {
    /// Prints `Token([REDACTED])`, never the token.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Token([REDACTED])")
    }
}

impl Serialize for Token {
    /// The token itself, as the API needs it.
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Token {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self)
    }
}

/// A string, as serialized.
#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for Token {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Token".into()
    }

    fn json_schema(
        generator: &mut schemars::SchemaGenerator,
    ) -> schemars::Schema {
        String::json_schema(generator)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Note: This is a real key but it's been disabled. As is warned in the
    // docs above, do not use a string literal for a real key. There is no
    // TryFrom<&'static str> for Key for this reason.
    const API_KEY: &str = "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";

    #[test]
    fn test_key() {
        let key = Key::try_from(API_KEY.to_string()).unwrap();
        assert_eq!(AsRef::<[u8]>::as_ref(&key.read()), API_KEY.as_bytes());
    }

    #[test]
    fn test_debug_is_redacted() {
        let key = Key::try_from(API_KEY.to_string()).unwrap();
        for debug in [format!("{key:?}"), format!("{key:#?}")] {
            assert_eq!(debug, "Key([REDACTED])");
            // Belt and braces: no 8-byte window of the key appears.
            assert!(
                API_KEY
                    .as_bytes()
                    .windows(8)
                    .all(|w| !debug.contains(std::str::from_utf8(w).unwrap()))
            );
        }
    }

    // `Key` must wipe itself on drop.
    const _: fn() = || {
        fn assert_zeroize_on_drop<T: zeroize::ZeroizeOnDrop>() {}
        assert_zeroize_on_drop::<Key>();
        assert_zeroize_on_drop::<Token>();
    };

    #[test]
    fn token_debug_is_redacted_and_serde_is_not() {
        let token = Token::from("not-a-real-token".to_string());
        assert_eq!(format!("{token:?}"), "Token([REDACTED])");
        assert_eq!(format!("{token:#?}"), "Token([REDACTED])");
        let json = serde_json::to_string(&token).unwrap();
        assert_eq!(json, r#""not-a-real-token""#);
        assert_eq!(serde_json::from_str::<Token>(&json).unwrap(), token);
    }

    #[test]
    fn test_invalid_key_length() {
        let key = "test_key".to_string();
        let err = Key::try_from(key).unwrap_err();
        assert_eq!(err.to_string(), "Invalid key length: 8 (expected 108)");
    }

    /// Refused where it is read, not at the first request (which panicked, or
    /// sent a token as a key), and without quoting it.
    #[test]
    fn what_is_no_api_key_is_refused() {
        let token = format!("sk-ant-oat01-{}", "x".repeat(LEN - 13));
        for (bad, why) in [
            (token.clone(), InvalidKey::AccessToken),
            (token[..50].into(), InvalidKey::AccessToken),
            (format!("{}\n", &API_KEY[1..]), InvalidKey::Character),
            (format!("{}\0", &API_KEY[1..]), InvalidKey::Character),
            (format!("{API_KEY}\n"), InvalidKey::Length { actual: 109 }),
        ] {
            let error = Key::try_from(bad.clone()).unwrap_err();
            assert_eq!(error, why);
            let shown = format!("{error} {error:?}");
            for part in bad.as_bytes().windows(8) {
                let part = String::from_utf8_lossy(part);
                assert!(!shown.contains(&*part), "{part:?} in {shown}");
            }
        }
        // Any other byte makes a header, if not a key.
        #[cfg(feature = "client")]
        for byte in (0..=u8::MAX).filter(|b| *b != b'\n') {
            let mut key = API_KEY.as_bytes().to_vec();
            key[LEN - 1] = byte;
            let _ = Key::try_from(key).map(|key| key.header());
        }
    }

    // Made up: a real token would not be a literal here.
    const TOKEN: &str = "sk-ant-oat01-not_a-real.token~+/==";

    #[test]
    fn a_bearer_token_has_any_length_and_is_redacted() {
        let key = Key::bearer(TOKEN.to_string()).unwrap();
        assert_eq!(key.read(), TOKEN.as_bytes());
        assert_eq!(format!("{key:?}"), "Key([REDACTED])");
    }

    #[test]
    fn a_text_that_quotes_the_credential_is_known() {
        let sent = |secret: &str| -> Sent {
            Arc::new(Key::bearer(secret.into()).unwrap()).into()
        };
        let sent = sent("sk-ant-oat01-Abc_Def-Ghi123456789");
        for quotes in [
            "got sk-ant-oat01-Abc_Def-Ghi123456789!",
            "sk-ant-oat01-Abc_Def-",
            "...ABC_DEF-...",
            r"\u0041bc_Def-",
            r"\u0041\u0062\u0063\u005f\u0044\u0065\u0066\u002d",
        ] {
            assert!(sent.is_in(quotes), "{quotes}");
            assert_eq!(sent.shown(quotes), Sent::QUOTED);
        }
        for other in [
            "an access token starts with `sk-ant-oat01-`",
            "sk-ant-oat01-Abc_Def",
            "",
            r"\",
            r"\u",
            r"\u00é",
            r"\ud800",
        ] {
            assert_eq!(sent.shown(other), other);
        }
        assert!(!Sent::default().is_in("sk-ant-oat01-Abc_Def-"));
    }

    /// Refused where it is read, and without quoting it.
    #[test]
    fn a_malformed_token_is_refused() {
        for bad in ["", "sk-ant-oat01-abc\n", "sk ant", "sk-ant-é"] {
            let err = Key::bearer(bad.to_string()).unwrap_err().to_string();
            assert!(!err.contains("sk-ant"), "{err}");
        }
    }

    #[cfg(feature = "client")]
    #[test]
    fn each_kind_has_its_header() {
        let (name, value) =
            Key::try_from(API_KEY.to_string()).unwrap().header();
        assert_eq!((name.as_str(), value.is_sensitive()), ("x-api-key", true));
        assert_eq!(value, API_KEY);

        let (name, value) = Key::bearer(TOKEN.to_string()).unwrap().header();
        assert_eq!(
            (name.as_str(), value.is_sensitive()),
            ("authorization", true)
        );
        assert_eq!(value, format!("Bearer {TOKEN}"));
    }
}
