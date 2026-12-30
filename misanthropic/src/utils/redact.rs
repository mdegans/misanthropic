//! What a log, or an error, shows of JSON that can have secrets in it.
#![deny(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::string_slice,
    clippy::todo,
    clippy::unimplemented,
    clippy::unreachable,
    clippy::unwrap_used
)] // What it reads comes from servers and proxies: nothing here may panic
use super::REDACTED;
use std::borrow::Cow;

/// The keys whose string value is a secret.
const SECRET: [&str; 6] = [
    "access_token",
    "assertion",
    "authorization_token",
    "fallback_credit_token",
    "refresh_token",
    "token",
];

/// How many times over JSON can be quoted in JSON and still be read. A string
/// with more in it is left out whole. No one quotes it so often: the backslashes
/// before a quote double each time, to 255 of them here.
const DEPTH: u8 = 8;

/// `json` for a log, or to show, without its secrets. The one place that
/// knows them: every line that logs a request or a response goes through it,
/// and a body that an error shows. A response's line does by way of
/// [`Sent::logged`](crate::key::Sent::logged), which also knows the credential
/// that was sent, by any name.
///
/// - The value of a key that names a token or a credential: a
///   [`FallbackCredit`], a [`ResumptionToken`], an [`McpServer`]'s
///   `authorization_token`, what a token endpoint takes and gives.
/// - The URL of an [`McpServer`], after its host: see
///   [`redact_url`](crate::tool::redact_url).
/// - Both in JSON that is quoted inside a string too, as a proxy quotes the
///   request it got, up to [`DEPTH`] times over. A string that had one in it is
///   quoted anew, so its other escapes may be spelled differently.
///
/// Works on the text, so that a body logged because it does not parse, many
/// lines of results or a pretty-printed request are all covered, as is one
/// with stray quotes around the JSON, or cut off. The value of *any* such key
/// goes, a tool input's too, and one that a message only talks about: only the
/// log is the poorer.
///
/// [`FallbackCredit`]: crate::prompt::FallbackCredit
/// [`McpServer`]: crate::tool::McpServer
/// [`ResumptionToken`]: crate::prompt::ResumptionToken
pub(crate) fn redact(json: &str) -> String {
    redact_nested(json, DEPTH)
}

/// [`redact`], for `json` that may have more quoted in it `depth` times over.
fn redact_nested(json: &str, depth: u8) -> String {
    let mut out = String::with_capacity(json.len());
    let mut rest = json;
    // How many brackets are open since a `mcp_servers`, while one is.
    let mut servers: Option<usize> = None;
    loop {
        // If there are escaped quotes outside a string, its own are missing, or
        // else a stray backslash is before the first, and a string starts there.
        let (mut between, mut end) = until_quote(rest, true);
        let shown = redact_string(between, depth);
        if shown == between
            && let Some((before, _)) = between.split_once('"')
        {
            between = before;
            end = rest.strip_prefix(before).unwrap_or(end);
            out.push_str(before);
        } else {
            out.push_str(&shown);
        }
        servers = brackets(servers, between);
        let Some(inside) = end.strip_prefix('"') else {
            let Some(next) = end.strip_prefix('\n') else {
                return out;
            };
            out.push('\n');
            rest = next;
            continue;
        };

        let (string, end) = until_quote(inside, true);
        out.push('"');
        out.push_str(&redact_string(string, depth));
        let Some(after) = end.strip_prefix('"').filter(|s| ends_string(s))
        else {
            // The first quote was a stray one, and the last may be where a
            // string starts. (Or it is the end, and there is no more.)
            servers = brackets(servers, string);
            rest = end;
            continue;
        };
        out.push('"');
        rest = after;

        // A key, if a value follows.
        let Some(value) = after.trim_start().strip_prefix(':') else {
            continue;
        };
        let value = value.trim_start();
        let key = unescape(string);
        if key == "mcp_servers" && value.starts_with('[') {
            servers = servers.or(Some(0));
        }
        let is_url = key == "url" && servers.is_some();
        if !is_url && !SECRET.contains(&key.as_ref()) {
            continue;
        }
        let Some(inside) = value.strip_prefix('"') else {
            continue;
        };
        let colon = after.len().saturating_sub(value.len());
        out.push_str(after.get(..colon).unwrap_or(":"));
        // To its quote, or to the end: here a line break is no reason to stop.
        let (secret, end) = until_quote(inside, false);
        let closed = end.strip_prefix('"');
        // The host of a URL that is cut off could be its user.
        let shown = closed.filter(|_| is_url).map_or(REDACTED.into(), |_| {
            crate::tool::redact_url(&unescape(secret))
        });
        out.push('"');
        out.push_str(&shown);
        out.push('"');
        rest = closed.unwrap_or(end);
    }
}

/// `text` up to its next quote that is not escaped, or the end of the `line` if
/// it comes first, and the rest, from there.
fn until_quote(text: &str, line: bool) -> (&str, &str) {
    let mut escaped = false;
    text.find(|c| {
        let ends = (c == '"' && !escaped) || (c == '\n' && line);
        escaped = c == '\\' && !escaped;
        ends
    })
    .and_then(|end| text.split_at_checked(end))
    .unwrap_or((text, ""))
}

/// Whether `after` can follow the closing quote of a string.
fn ends_string(after: &str) -> bool {
    let next = after.trim_start();
    next.is_empty()
        || next.starts_with([',', ':', ']', '}'])
        || after.starts_with(['\r', '\n'])
}

/// How many brackets are open after `json`, which is outside a string.
fn brackets(open: Option<usize>, json: &str) -> Option<usize> {
    json.bytes().fold(open, |open, byte| match (open, byte) {
        (Some(open), b'[') => Some(open.saturating_add(1)),
        (Some(open), b']') => open.checked_sub(1).filter(|&n| n > 0),
        (open, _) => open,
    })
}

/// A `string`, given without its quotes, without the secrets of the JSON that
/// is quoted in it.
fn redact_string(string: &str, depth: u8) -> Cow<'_, str> {
    let text = unescape(string);
    if !text.contains('"') {
        return string.into();
    }
    let Some(depth) = depth.checked_sub(1) else {
        return REDACTED.into();
    };
    let redacted = redact_nested(&text, depth);
    if redacted == text {
        return string.into();
    }
    // It can't fail for a string, but if it did, this shows nothing.
    let quoted = serde_json::to_string(&redacted).unwrap_or_default();
    quoted
        .strip_prefix('"')
        .and_then(|quoted| quoted.strip_suffix('"'))
        .unwrap_or(REDACTED)
        .to_owned()
        .into()
}

/// What a `string` says, given without its quotes. One that is cut off, or no
/// JSON, is taken too: what is no escape in it stays as it is.
fn unescape(string: &str) -> Cow<'_, str> {
    /// The character that a backslash and the start of `code` stand for, and
    /// what follows it.
    fn escape(code: &str) -> Option<(char, &str)> {
        let mut chars = code.chars();
        let char = match chars.next()? {
            char @ ('"' | '\\' | '/') => char,
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let (hex, after) = chars.as_str().split_at_checked(4)?;
                let code = u32::from_str_radix(hex, 16).ok()?;
                return Some((char::from_u32(code)?, after));
            }
            _ => return None,
        };
        Some((char, chars.as_str()))
    }

    if !string.contains('\\') {
        return string.into();
    }
    // This reads the two escapes of a character past U+FFFF as one.
    if let Ok(text) = serde_json::from_str::<String>(&format!("\"{string}\"")) {
        return text.into();
    }
    let mut text = String::with_capacity(string.len());
    let mut rest = string;
    while let Some((before, code)) = rest.split_once('\\') {
        text.push_str(before);
        let (char, after) = escape(code).unwrap_or(('\\', code));
        text.push(char);
        rest = after;
    }
    text.push_str(rest);
    text.into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // A test that panics has failed
mod tests {
    use super::redact;
    use crate::{
        Prompt,
        prompt::{FallbackCredit, ResumptionToken},
        response::{Message, ResumptionStatus, StopDetails},
        tool::McpServer,
    };

    #[test]
    fn no_token_of_a_request_or_response_is_logged() {
        const SECRET: &str = "s3cr3t";
        let strict = Prompt::user("Hi.").fallback_credit_token(SECRET);
        let request = Prompt::user(format!("Say \"token\": \"{SECRET}\"."))
            .fallback_credit_token(FallbackCredit::from(SECRET).best_effort())
            .resumption(ResumptionToken::from(SECRET))
            .add_mcp_server(
                McpServer::new("a", "https://x.example/").authorization_token(
                    crate::key::Token::new(SECRET.into()).serialized(),
                ),
            );
        let mut response: Message = serde_json::from_str(include_str!(
            "../../test/data/prewarm/resumable.response.json"
        ))
        .unwrap();
        response.stop_details = Some(Box::new(
            StopDetails::default()
                .fallback_credit(SECRET, true)
                .resumption(ResumptionStatus::available(SECRET)),
        ));

        for json in [
            serde_json::to_string(&strict).unwrap(),
            serde_json::to_string(&request).unwrap(),
            serde_json::to_string_pretty(&request).unwrap(),
            serde_json::to_string(&response).unwrap(),
        ] {
            let logged = redact(&json);
            assert!(!logged.contains(SECRET), "{logged}");
            assert!(logged.contains(r#""[REDACTED]""#), "{logged}");
            // The rest is as it was.
            let shown = logged
                .replace("x.example/[REDACTED]", "x.example/")
                .replace("[REDACTED]", SECRET);
            assert_eq!(shown, json);
        }
    }

    /// As a proxy quotes the request it got, in an error or a line of its log.
    #[test]
    fn json_quoted_in_a_string_is_redacted_too() {
        for (json, logged) in [
            (
                r#"{"error":"got {\"token\":\"a\",\"b\":[1]}","token":"b"}"#,
                r#"{"error":"got {\"token\":\"[REDACTED]\",\"b\":[1]}","token":"[REDACTED]"}"#,
            ),
            // Not a value of JSON's.
            (
                r#"in="{\"token\":\"a\"}" status=400 out="{\"token\":\"b\"}""#,
                r#"in="{\"token\":\"[REDACTED]\"}" status=400 out="{\"token\":\"[REDACTED]\"}""#,
            ),
            // Pretty-printed, and with its quotes as other languages write them.
            (
                r#"{"a":"{\n  \"token\": \"a\"\n}"}"#,
                r#"{"a":"{\n  \"token\": \"[REDACTED]\"\n}"}"#,
            ),
            (
                r#"{"a":"{\u0022token\u0022:\u0022a\u0022}"}"#,
                r#"{"a":"{\"token\":\"[REDACTED]\"}"}"#,
            ),
            // Cut off: the inner text, both, at the end of a line, in the
            // middle of an escape, and at the start.
            (
                r#"{"a":"{\"token\":\"ab...","b":1}"#,
                r#"{"a":"{\"token\":\"[REDACTED]\"","b":1}"#,
            ),
            (
                r#"{"a":"{\"token\":\"ab"#,
                r#"{"a":"{\"token\":\"[REDACTED]\""#,
            ),
            (
                "{\"a\":\"{\\\"token\\\":\\\"ab\n{\"token\":\"b\"}",
                "{\"a\":\"{\\\"token\\\":\\\"[REDACTED]\\\"\n{\"token\":\"[REDACTED]\"}",
            ),
            (
                r#"{"a":"\q{\"token\":\"ab\"#,
                r#"{"a":"\\q{\"token\":\"[REDACTED]\""#,
            ),
            // The other escapes, where the text is not JSON as a whole.
            (
                r#"{"a":"\q\b\f\n\r\t\u0041{\"token\":\"ab"#,
                r#"{"a":"\\q\b\f\n\r\tA{\"token\":\"[REDACTED]\""#,
            ),
            (
                r#"1,\"token\":\"a\"}","token":"b"}"#,
                r#"1,\"token\":\"[REDACTED]\"}","token":"[REDACTED]"}"#,
            ),
            // The URL of an MCP server, and no other.
            (
                r#"["{\"url\":\"https://a.b/c\",\"mcp_servers\":[{\"url\":\"https://a.b/c\"}]}"]"#,
                r#"["{\"url\":\"https://a.b/c\",\"mcp_servers\":[{\"url\":\"https://a.b/[REDACTED]\"}]}"]"#,
            ),
            // Without a secret, the escapes stay as they were written.
            (
                r#"{"a":"\u0022b\u0022: \/ \"c\" \ud83d\ude00"}"#,
                r#"{"a":"\u0022b\u0022: \/ \"c\" \ud83d\ude00"}"#,
            ),
        ] {
            assert_eq!(redact(json), logged);
        }
    }

    #[test]
    fn json_is_redacted_however_often_it_is_quoted() {
        let mut json = String::from(r#"{"token":"s3cr3t","a":"b"}"#);
        for depth in 0..=super::DEPTH + 2 {
            let logged = redact(&json);
            assert!(!logged.contains("s3cr3t"), "{depth}: {logged}");
            // The rest is still there, but for what is quoted too deep.
            let mut text = logged;
            for _ in 0..depth.min(super::DEPTH) {
                text = serde_json::from_str(&text).unwrap();
            }
            let expected = match depth <= super::DEPTH {
                true => r#"{"token":"[REDACTED]","a":"b"}"#,
                false => r#""[REDACTED]""#,
            };
            assert_eq!(text, expected, "{depth}");
            json = serde_json::to_string(&json).unwrap();
        }
    }

    #[test]
    fn any_text_is_taken() {
        for (json, logged) in [
            ("", ""),
            ("token", "token"),
            (r#"{"a":"token"}"#, r#"{"a":"token"}"#),
            (r#"["token","b"]"#, r#"["token","b"]"#),
            (r#"{"token":null}"#, r#"{"token":null}"#),
            (r#"{"token":"a\"b"}"#, r#"{"token":"[REDACTED]"}"#),
            (r#"{"\u0074oken":"a"}"#, r#"{"\u0074oken":"[REDACTED]"}"#),
            // Cut off, as a body that doesn't parse can be.
            (r#"{"token" : "abc"#, r#"{"token" : "[REDACTED]""#),
            // After a stray backslash.
            (r#"C:\"token":"a""#, r#"C:\"token":"[REDACTED]""#),
            // Several lines, not ASCII.
            (
                "{\"token\":\"é\"}\n{\"token\":\"b\",\"c\":\"ü\"}",
                "{\"token\":\"[REDACTED]\"}\n{\"token\":\"[REDACTED]\",\"c\":\"ü\"}",
            ),
            // Quotes that are no JSON's, before it or in between.
            (
                r#"Bad request" {"mcp_servers":[{"token":"a","url":"https://a.b/c"}]}"#,
                r#"Bad request" {"mcp_servers":[{"token":"[REDACTED]","url":"https://a.b/[REDACTED]"}]}"#,
            ),
            (
                r#"5" by "6", then "{"token":"a","b":"c"}" and {"token":"b"}"#,
                r#"5" by "6", then "{"token":"[REDACTED]","b":"c"}" and {"token":"[REDACTED]"}"#,
            ),
            (
                "it said \"no\n{\"token\":\"a\"}\n\"\n{\"token\":\"b\"}",
                "it said \"no\n{\"token\":\"[REDACTED]\"}\n\"\n{\"token\":\"[REDACTED]\"}",
            ),
            // The other names of one.
            (
                r#"{"assertion":"a","access_token":"b","refresh_token":"c"}"#,
                r#"{"assertion":"[REDACTED]","access_token":"[REDACTED]","refresh_token":"[REDACTED]"}"#,
            ),
            // A URL only in an MCP server, whatever is nested in it or cut
            // off.
            (
                r#"{"url":"https://a.b/c","mcp_servers":[{"x":[1,["]"]],"url":"https://a.b:8/c?d"}],"u":{"url":"https://a.b/c"}}"#,
                r#"{"url":"https://a.b/c","mcp_servers":[{"x":[1,["]"]],"url":"https://a.b:8/[REDACTED]"}],"u":{"url":"https://a.b/c"}}"#,
            ),
            (
                r#"{"mcp_servers":[{"url":"https:\/\/a.b\/c"#,
                r#"{"mcp_servers":[{"url":"[REDACTED]""#,
            ),
            (
                r#"{"mcp_servers":[],"url":"x"}"#,
                r#"{"mcp_servers":[],"url":"x"}"#,
            ),
            (
                r#"{"mcp_servers":null,"url":"x"}"#,
                r#"{"mcp_servers":null,"url":"x"}"#,
            ),
        ] {
            assert_eq!(redact(json), logged);
        }
    }
}
