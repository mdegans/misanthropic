//! [`Key`] is a wrapper around an Anthropic API key or access token: zeroized
//! on drop, redacted in [`Debug`](std::fmt::Debug) output. [`Token`] is the
//! same for a token that goes in the body of a request.
use serde::{Deserialize, Serialize};
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::utils::REDACTED;

mod sent;
pub(crate) use sent::Sent;
#[cfg(feature = "client")]
pub(crate) use sent::{Secret, Secrets};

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
#[cfg(feature = "client")]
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
        parts.windows(3).any(|three| {
            matches!(three, [head, claims, signature]
                if head.len() >= LONG
                    && claims.len() >= LONG
                    && !signature.is_empty()
                    && is_object(head))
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
    // No arm can overflow: its range has at most 26 letters, or 10 digits.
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
        // This can never panic, because no `Key` has a byte that a header can't
        // hold: `try_from` refuses the control characters, and `bearer` takes
        // only what `is_token` does.
        let mut value = value.expect("a header value");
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
/// It is not serialized either: [`REDACTED`](Self::REDACTED) stands in for
/// it, so a saved [`Prompt`] says that there was one. The `Client` puts the
/// token itself into the requests it sends: while it serializes one,
/// everything that is serialized on that thread has the real token, a
/// [`Serialize`] of your own that saves the prompt elsewhere on the way
/// included. If something else has to have it,
/// such as a transport of your own, opt in with
/// [`serialized`](Self::serialized):
///
/// ```
/// # use misanthropic::key::Token;
/// # fn main() -> Result<(), serde_json::Error> {
/// # let secret = String::from("not-a-token");
/// let token = Token::new(secret);
/// assert_eq!(serde_json::to_string(&token)?, r#""[REDACTED]""#);
/// let token = token.serialized();
/// assert_eq!(serde_json::to_string(&token)?, r#""not-a-token""#);
/// # Ok(())
/// # }
/// ```
///
/// # In errors and logs
///
/// A server, or a proxy on the way to it, can quote the request in its answer.
/// The `Client` leaves the secrets of a request out of the errors it makes of
/// that, and out of its log: the credential, the tokens of MCP servers, the
/// [fallback credit] and [resumption] tokens, and what can be a secret in the
/// URL of an MCP server or in the query of your own
/// [`base_url`](crate::Client). It finds them by their name in JSON, and by
/// their value anywhere, escaped for JSON or HTML too: 8 characters of a token
/// in a row are enough.
///
/// **A token shorter than 8 characters is found only by its name in JSON**, as it
/// could be part of any word. A real token is longer.
///
/// In a URL these can be secrets: the user name, the password, every value of
/// the query, and every part of the path but one of only small letters, `-`,
/// `_` and `.`, which is taken for words (`messages-endpoint`). They are found
/// by 16 characters in a row, and so not at all if they are shorter; the
/// password by 8. So **a key that is short or all words belongs in the token**,
/// not in the path. **The host is never left out**, so don't use one with a
/// secret in its name.
///
/// [fallback credit]: crate::prompt::FallbackCredit
/// [resumption]: crate::prompt::ResumptionToken
/// [`McpServer::authorization_token`]: crate::tool::McpServer::authorization_token
/// [`Prompt`]: crate::Prompt
/// [`IdentityToken`]: crate::federation::IdentityToken
/// [`Debug`]: std::fmt::Debug
#[derive(Clone, ZeroizeOnDrop)]
pub struct Token {
    text: String,
    serialized: bool,
}

impl Token {
    /// What a token is serialized as, unless it is
    /// [`serialized`](Self::serialized).
    pub const REDACTED: &str = REDACTED;

    /// Takes the [`String`] over without a copy. It is not a `&str`, as a
    /// token should not be a string literal.
    pub fn new(token: String) -> Self {
        Self {
            text: token,
            serialized: false,
        }
    }

    /// Serialize this token, and its clones, **in the clear**. One that is
    /// deserialized has to opt in again.
    pub fn serialized(mut self) -> Self {
        self.serialized = true;
        self
    }

    /// Read the token. It is zeroized on drop.
    pub fn read(&self) -> &str {
        &self.text
    }

    /// Whether this only stands in for a token, which was left out when it was
    /// serialized. The `Client` refuses to send it: set the token again.
    pub fn is_redacted(&self) -> bool {
        self.text == Self::REDACTED
    }
}

#[cfg(feature = "client")]
thread_local! {
    /// Whether what is serialized on this thread is a request to send.
    static SENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Do `serialize` with every [`Token`] in the clear, for a request. The caller
/// can send any type that serializes, so this can't be an argument.
#[cfg(feature = "client")]
pub(crate) fn sending<T>(serialize: impl FnOnce() -> T) -> T {
    /// Puts back what was, also if `serialize` panics.
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            SENDING.set(self.0);
        }
    }

    let _reset = Reset(SENDING.replace(true));
    serialize()
}

/// By the token alone, not by whether it is [`serialized`](Token::serialized).
#[cfg(any(feature = "partial-eq", test))]
impl PartialEq for Token {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

/// Takes the [`String`] over without a copy. There is no `From<&str>`: a token
/// should not be a string literal.
impl From<String> for Token {
    fn from(token: String) -> Self {
        Self::new(token)
    }
}

impl std::fmt::Debug for Token {
    /// Prints `Token([REDACTED])`, never the token.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Token([REDACTED])")
    }
}

impl Serialize for Token {
    /// [`REDACTED`](Self::REDACTED), but the token itself in a request the
    /// `Client` sends or if it is [`serialized`](Self::serialized).
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        #[cfg(feature = "client")]
        let sending = SENDING.get();
        #[cfg(not(feature = "client"))]
        let sending = false;

        serializer.serialize_str(match self.serialized || sending {
            true => &self.text,
            false => Self::REDACTED,
        })
    }
}

impl<'de> Deserialize<'de> for Token {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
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
    fn a_token_is_serialized_only_by_choice() {
        const JSON: &str = r#""not-a-real-token""#;
        let json = |token: &Token| serde_json::to_string(token).unwrap();

        let token = Token::from("not-a-real-token".to_string());
        assert_eq!(json(&token), r#""[REDACTED]""#);
        assert!(!token.is_redacted());
        let left_out: Token = serde_json::from_str(&json(&token)).unwrap();
        assert!(left_out.is_redacted());

        let chosen = token.clone().serialized();
        assert_eq!(json(&chosen), JSON);
        assert_eq!(json(&chosen.clone()), JSON);
        for token in [&token, &chosen] {
            assert_eq!(format!("{token:?}"), "Token([REDACTED])");
            assert_eq!(format!("{token:#?}"), "Token([REDACTED])");
        }

        // Taken in the clear, but not given back so.
        let read: Token = serde_json::from_str(JSON).unwrap();
        assert_eq!(read, token);
        assert_eq!(json(&read), r#""[REDACTED]""#);
    }

    /// Only while a request is serialized, and not after a panic in that.
    #[cfg(feature = "client")]
    #[test]
    fn a_request_has_the_token() {
        let token = Token::from("not-a-real-token".to_string());
        let json = || serde_json::to_string(&token).unwrap();
        assert_eq!(sending(json), r#""not-a-real-token""#);
        assert_eq!(json(), r#""[REDACTED]""#);
        let panics = std::panic::AssertUnwindSafe(|| sending(|| panic!()));
        std::panic::catch_unwind(panics).unwrap_err();
        assert_eq!(json(), r#""[REDACTED]""#);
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
