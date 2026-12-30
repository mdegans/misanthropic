//! Reading a saved [`Prompt`]: from `--load`, or dropped into the browser.
//!
//! The file must be a `Prompt` and nothing else. It must also come back out
//! as the bytes it was read from: a transcript that changed on the way in
//! (a feature that rewrites text, maps read in another order) is not what
//! the agent saw, so it is refused rather than quietly sent. When its name is
//! a SHA-256 (an agent runner's prompt log may name each dump by the digest
//! of its bytes), the digest is checked too.

use std::path::Path;

use misanthropic::{key::Token, Prompt};
use sha2::{Digest, Sha256};

/// Why a saved prompt was refused.
#[derive(Debug)]
pub enum LoadError {
    /// The file could not be read.
    Read(String),
    /// The bytes are not a `Prompt`.
    NotAPrompt(String),
    /// The name is a SHA-256, and not the bytes'.
    Digest { named: String, actual: String },
    /// The bytes differ from the re-serialized prompt only in line endings
    /// (CRLF where it writes LF): a checkout or editor that translated them.
    /// Refused like any other change; the check stays byte-exact.
    LineEndings,
    /// The prompt does not re-serialize to the bytes it was read from.
    Altered {
        at: usize,
        read: usize,
        written: usize,
    },
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(e) => write!(f, "could not read the file: {e}"),
            Self::NotAPrompt(e) => write!(
                f,
                "not a saved Prompt (the JSON of a misanthropic `Prompt`, \
                 as Save writes it): {e}"
            ),
            Self::Digest { named, actual } => write!(
                f,
                "the file is named for SHA-256 {named} but its bytes hash \
                 to {actual}: it is not the transcript it claims to be"
            ),
            Self::LineEndings => write!(
                f,
                "the file has CRLF line endings where a saved prompt has LF \
                 (a git checkout with `core.autocrlf`, or an editor, \
                 translated them), so its bytes are not the ones recorded. \
                 Restore the original bytes (for a file in git, mark it \
                 `-text` in .gitattributes and check it out again)"
            ),
            Self::Altered { at, read, written } => write!(
                f,
                "the prompt does not re-serialize to the bytes it was read \
                 from (first difference at byte {at}; {read} bytes read, \
                 {written} written back), so what would be sent is not what \
                 was recorded. Is the backend built with misanthropic's \
                 `langsan` feature (it rewrites text on read)?"
            ),
        }
    }
}

impl std::error::Error for LoadError {}

/// Read `path` as a saved prompt.
pub async fn read(path: &Path) -> Result<Prompt, LoadError> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| LoadError::Read(e.to_string()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    parse(&bytes, name.as_deref())
}

/// Parse `bytes`, saved under `name`, as a prompt, and check it.
pub fn parse(bytes: &[u8], name: Option<&str>) -> Result<Prompt, LoadError> {
    if let Some(named) = name.and_then(digest_name) {
        let actual = hex(&Sha256::digest(bytes));
        if actual != named {
            return Err(LoadError::Digest {
                named: named.to_string(),
                actual,
            });
        }
    }
    let prompt: Prompt = serde_json::from_slice(bytes)
        .map_err(|e| LoadError::NotAPrompt(locate(&e)))?;
    // As it was read: a prompt somebody wrote can have the tokens themselves.
    let mut same = prompt.clone();
    for server in same.mcp_servers.iter_mut().flatten() {
        let token = server.authorization_token.take();
        server.authorization_token = token.map(Token::serialized);
    }
    let written = serde_json::to_vec_pretty(&same)
        .map_err(|e| LoadError::NotAPrompt(locate(&e)))?;
    // A trailing newline is the only difference an editor or `>>` adds.
    let read = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if read != written.as_slice() {
        let lf: Vec<u8> = String::from_utf8_lossy(bytes)
            .replace("\r\n", "\n")
            .into_bytes();
        if read.contains(&b'\r')
            && lf.strip_suffix(b"\n").unwrap_or(&lf) == written.as_slice()
        {
            return Err(LoadError::LineEndings);
        }
        let at = read
            .iter()
            .zip(&written)
            .position(|(a, b)| a != b)
            .unwrap_or(read.len().min(written.len()));
        return Err(LoadError::Altered {
            at,
            read: read.len(),
            written: written.len(),
        });
    }
    Ok(prompt)
}

/// What kind of serde error, and where: never its message, which can quote
/// a string from the file (an agent's words) into a log or the page.
fn locate(error: &serde_json::Error) -> String {
    let kind = match error.classify() {
        serde_json::error::Category::Io => "an I/O error",
        serde_json::error::Category::Syntax => "malformed JSON",
        serde_json::error::Category::Data => "JSON of another shape",
        serde_json::error::Category::Eof => "JSON cut short",
    };
    format!("{kind} at line {}, column {}", error.line(), error.column())
}

/// Text in scripts misanthropic's `langsan` allow-list leaves out (Arabic,
/// Devanagari, Hebrew, Thai), beside some it keeps.
pub(crate) const PROBE: &str = "Café 😀 Ελληνικά 日本語 مرحبا नमस्ते שלום ไทย";

/// Whether text survives this build: misanthropic's `langsan` feature,
/// when Cargo turns it on, rewrites strings outside its allow-list as they
/// are built or read.
pub fn text_survives() -> bool {
    use misanthropic::prompt::{message::Role, Message};
    let built = Message::from((Role::User, PROBE)).content.to_string() == PROBE;
    let read = serde_json::from_str::<Message>(&format!(
        r#"{{"role":"user","content":[{{"type":"text","text":"{PROBE}"}}]}}"#
    ))
    .is_ok_and(|m| m.content.to_string() == PROBE);
    built && read
}

/// The digest a file name claims, if it is `<64 hex>.json`.
fn digest_name(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".json")?;
    (stem.len() == 64 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(stem)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use misanthropic::prompt::{message::Role, Message};

    use super::*;
    use crate::session::tests::transcript;

    fn saved(prompt: &Prompt) -> Vec<u8> {
        serde_json::to_vec_pretty(prompt).unwrap()
    }

    #[test]
    fn a_saved_prompt_loads_as_it_was() {
        let prompt = transcript();
        let bytes = saved(&prompt);
        assert_eq!(parse(&bytes, Some("x.json")).unwrap(), prompt);
    }

    #[test]
    fn a_digest_name_is_checked() {
        let bytes = saved(&transcript());
        let good = format!("{}.json", hex(&Sha256::digest(&bytes)));
        assert!(parse(&bytes, Some(&good)).is_ok());
        let bad = format!("{}.json", "0".repeat(64));
        assert!(matches!(
            parse(&bytes, Some(&bad)),
            Err(LoadError::Digest { .. })
        ));
    }

    #[test]
    fn anything_else_is_refused_by_name() {
        let err =
            parse(br#"{"name": "notes", "tools": {}}"#, None).unwrap_err();
        assert!(matches!(err, LoadError::NotAPrompt(_)));
        assert!(err.to_string().contains("not a saved Prompt"));
    }

    /// The refusal says where and what kind, never a string from the file.
    #[test]
    fn a_refusal_quotes_nothing_from_the_file() {
        let err = parse(
            br#"{"model": "m", "messages": [{"role": "user", "content": "SECRET"}], "max_tokens": "SECRET2"}"#,
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(!err.contains("SECRET"), "{err}");
        assert!(err.contains("line 1"), "{err}");
    }

    /// CRLF is refused (the check is byte-exact), and the refusal names
    /// the line endings as the cause.
    #[test]
    fn crlf_is_refused_and_named() {
        let lf = String::from_utf8(saved(&transcript())).unwrap();
        let crlf = lf.replace('\n', "\r\n");
        let err = parse(crlf.as_bytes(), None).unwrap_err();
        assert!(matches!(err, LoadError::LineEndings), "{err}");
        assert!(err.to_string().contains("CRLF"));
        // With a trailing CRLF too.
        let trailing = format!("{crlf}\r\n");
        assert!(matches!(
            parse(trailing.as_bytes(), None),
            Err(LoadError::LineEndings)
        ));
    }

    #[test]
    fn a_compact_file_is_refused_as_altered() {
        // Same prompt, other bytes: what was recorded can't be shown to be
        // what is sent.
        let bytes = serde_json::to_vec(&transcript()).unwrap();
        assert!(matches!(
            parse(&bytes, None),
            Err(LoadError::Altered { .. })
        ));
    }

    /// A token somebody put in the file is no reason to refuse it.
    #[test]
    fn a_prompt_with_an_mcp_token_loads() {
        let server = misanthropic::tool::McpServer::new("a", "https://a.test")
            .authorization_token(Token::new("t0ken".into()).serialized());
        let prompt = Prompt::user("Hi.").add_mcp_server(server);
        let bytes = saved(&prompt);
        assert!(String::from_utf8_lossy(&bytes).contains("t0ken"));
        assert_eq!(parse(&bytes, None).unwrap(), prompt);
    }

    /// Every script must reach the API unchanged. `langsan` would strip
    /// those outside its allow-list on read. In the shipping build (`cargo
    /// test -p chat-backend`, run with `CHAT_BACKEND_STRICT=1` by `just
    /// test` and CI) it is off and the text must load as it is. Built
    /// beside the workspace with `--all-features`, langsan is on, and then
    /// the load must refuse rather than send an altered prompt.
    #[test]
    fn text_outside_latin_survives_or_the_load_is_refused() {
        let text = PROBE;
        // Built as bytes, so the text is in the file whatever this build
        // does to strings it constructs.
        let prompt = Prompt::default()
            .messages([Message::from((Role::User, "PLACEHOLDER"))])
            .unwrap();
        let bytes = String::from_utf8(saved(&prompt))
            .unwrap()
            .replace("PLACEHOLDER", text)
            .into_bytes();
        let sanitizing = !text_survives();
        if std::env::var("CHAT_BACKEND_STRICT").is_ok_and(|v| v == "1") {
            assert!(!sanitizing, "the shipping build rewrites text");
        }
        match parse(&bytes, None) {
            Ok(loaded) => {
                assert!(!sanitizing);
                assert_eq!(loaded.messages[0].content.to_string(), text);
            }
            Err(LoadError::Altered { .. }) => assert!(sanitizing),
            Err(e) => panic!("unexpected: {e}"),
        }
    }
}
