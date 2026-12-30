//! What an error may show of what a server or a model wrote. The `Client` leaves
//! the secrets of a request out of the errors it makes, but those of a stream's
//! adapters, of a prompt or of a chat are made later, from parts that no longer
//! know the request. A server can quote it in any text of theirs, so these name
//! what didn't fit, and how much of it there was, and don't show it. It is in
//! the error's fields, for whoever wants it.
use std::borrow::Cow;

/// A `name` or an id that a server gave, for an error. It is none if it is
/// longer than any, or could be a key.
pub(crate) fn name(name: &str) -> Cow<'_, str> {
    /// Tools' names, the longest there are, have up to 128 characters, but
    /// seldom more than half of that. An API key has 108.
    const LONGEST: usize = 64;

    match name.len() > LONGEST || name.contains("sk-ant-") {
        true => format!("[{} bytes]", name.len()).into(),
        false => name.into(),
    }
}

/// [`name`] for each, as a list.
pub(crate) fn names(names: &[String]) -> String {
    let names: Vec<_> = names.iter().map(|each| name(each)).collect();
    names.join(", ")
}

/// `error` without the value that [`serde_json`] quotes when it is not what was
/// expected: its type, what was expected and where are still there.
pub(crate) fn json_error(error: &serde_json::Error) -> String {
    let text = error.to_string();
    // What starts the value, and what comes after it.
    let quotes = [
        ("string \"", "\", expected "),
        ("unknown variant `", "`, expected "),
        ("unknown variant `", "`, there are no "),
        ("unknown field `", "`, expected "),
        ("unknown field `", "`, there are no "),
    ];
    let shown = quotes.into_iter().find_map(|(start, end)| {
        let (before, rest) = text.split_once(start)?;
        // The last, as the value can have it too, and what is expected can't.
        let (value, after) = rest.rsplit_once(end)?;
        let value = match start.starts_with("string") {
            true => format!("[{} bytes]", value.len()).into(),
            false => name(value),
        };
        Some(format!("{before}{start}{value}{end}{after}"))
    });
    // An error of a type's own can quote it too.
    let text = shown.unwrap_or(text);
    text.split(' ').map(name).collect::<Vec<_>>().join(" ")
}

/// `Debug` for an error whose fields hold what a server or a model wrote: its
/// name, and what its `Display` says.
macro_rules! debug_by_display {
    ($($error:ident),* $(,)?) => {$(
        impl std::fmt::Debug for $error {
            /// What it says, without the content that its fields hold.
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_tuple(stringify!($error))
                    .field(&self.to_string())
                    .finish()
            }
        }
    )*};
}
pub(crate) use debug_by_display;

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-ant-api03-Zq7Xw2Vb9Nm4Kj6Hg8Fd3Sa5Po1Iu0Yt";

    #[test]
    fn a_name_is_shown_and_a_key_is_not() {
        for shown in ["", "get_weather", "toolu_01A09q90qw90lq917835lq9", "é"]
        {
            assert_eq!(name(shown), shown);
        }
        assert_eq!(name(KEY), "[45 bytes]");
        assert_eq!(name(&format!("a {KEY}")), "[47 bytes]");
        assert_eq!(name(&"x".repeat(65)), "[65 bytes]");
        assert_eq!(names(&["a".into(), KEY.into()]), "a, [45 bytes]");
    }

    #[test]
    fn a_json_error_says_what_was_expected_and_not_what_was_there() {
        #[derive(Debug, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Vote {
            choice: Choice,
        }
        #[derive(Debug, serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Choice {
            Yes,
            No,
        }
        let error = |json: String| {
            json_error(&serde_json::from_str::<Vote>(&json).unwrap_err())
        };

        assert_eq!(
            error(r#"{"choice": "maybe"}"#.into()),
            "unknown variant `maybe`, expected `yes` or `no` at line 1 \
             column 18"
        );
        assert_eq!(
            error(format!(r#"{{"choice": "{KEY}"}}"#)),
            "unknown variant `[45 bytes]`, expected `yes` or `no` at line 1 \
             column 58"
        );
        assert_eq!(
            error(format!(r#"{{"{KEY}": 1}}"#)),
            "unknown field `[45 bytes]`, expected `choice` at line 1 column 48"
        );
        // Short words, which one by one could pass.
        assert_eq!(
            error(r#""my 'token', expected \"x\"""#.into()),
            "invalid type: string \"[26 bytes]\", expected struct Vote at line \
             1 column 28"
        );
        assert!(error("{".into()).starts_with("EOF while parsing"));

        let own = <serde_json::Error as serde::de::Error>::custom(format!(
            "no such vote: {KEY}"
        ));
        assert_eq!(json_error(&own), "no such vote: [45 bytes]");
    }
}
