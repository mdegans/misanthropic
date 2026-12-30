//! [`Text`], the text of a [`Block`].
//!
//! [`Block`]: crate::prompt::message::Block

use std::borrow::{Borrow, Cow};

use serde::{Deserialize, Serialize};

/// The text of a [`Block::Text`]: a string, borrowed if `'static`. It derefs to
/// [`str`], and is made from one with [`From`].
///
/// The type is the same with the `langsan` feature and without it, so a crate
/// that turns the feature on doesn't break one that doesn't. What differs is
/// what the text says: with the feature, all but [`from_static`] sanitize what
/// they are given, as [`Block::Text`] describes.
///
/// [`Block::Text`]: crate::prompt::message::Block::Text
/// [`from_static`]: Text::from_static
#[derive(
    Clone,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    derive_more::Display,
)]
#[serde(transparent)]
pub struct Text(
    // Private, so that nothing gets around the sanitization.
    #[serde(deserialize_with = "sanitized_on_read")] Cow<'static, str>,
);

fn sanitized_on_read<'de, D>(
    deserializer: D,
) -> Result<Cow<'static, str>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(|text| sanitized(text.into()))
}

/// `text` as it is, or without what is not allowed with the `langsan` feature.
fn sanitized<'a>(text: Cow<'a, str>) -> Cow<'a, str> {
    #[cfg(feature = "langsan")]
    let text = match langsan::sanitize(&text) {
        Some(sanitized) => Cow::Owned(sanitized),
        None => text,
    };
    text
}

impl Text {
    /// Text that is part of your program, usable in a `const`. It is never
    /// sanitized, so don't leak a string that came from elsewhere into it: use
    /// [`From`].
    pub const fn from_static(text: &'static str) -> Self {
        Self(Cow::Borrowed(text))
    }

    /// Append `text`. With the `langsan` feature it is sanitized by itself, and
    /// what is there already is left alone.
    pub fn push_str(&mut self, text: &str) {
        self.0.to_mut().push_str(&sanitized(text.into()));
    }

    /// The text as a `str`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The text as a `String`, copied only if it is borrowed.
    pub fn into_owned(self) -> String {
        self.0.into_owned()
    }
}

impl std::ops::Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for Text {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<Cow<'static, str>> for Text {
    fn from(text: Cow<'static, str>) -> Self {
        Self(sanitized(text))
    }
}

impl From<&'static str> for Text {
    fn from(text: &'static str) -> Self {
        Cow::Borrowed(text).into()
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Cow::<'static, str>::Owned(text).into()
    }
}

impl From<Text> for Cow<'static, str> {
    fn from(text: Text) -> Self {
        text.0
    }
}

impl From<Text> for String {
    fn from(text: Text) -> Self {
        text.into_owned()
    }
}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for Text {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<Text> for str {
    fn eq(&self, other: &Text) -> bool {
        other == self
    }
}

impl PartialEq<Text> for &str {
    fn eq(&self, other: &Text) -> bool {
        other == self
    }
}

impl PartialEq<Text> for String {
    fn eq(&self, other: &Text) -> bool {
        other == self
    }
}

/// A plain string, as that is what it is on the wire.
#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for Text {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        String::schema_name()
    }

    fn schema_id() -> Cow<'static, str> {
        String::schema_id()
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

    #[test]
    fn converts_and_compares() {
        const HELLO: Text = Text::from_static("hello");
        assert_eq!(HELLO, "hello");
        assert_eq!(HELLO, *"hello");
        assert_eq!(HELLO, String::from("hello"));
        assert_eq!("hello", HELLO);
        assert_eq!(*"hello", HELLO);
        assert_eq!(String::from("hello"), HELLO);
        assert_eq!(HELLO.to_string(), "hello");
        assert_eq!(String::from(HELLO), "hello");
        assert_eq!(Cow::from(HELLO), "hello");

        let mut text = HELLO;
        text.push_str(" there");
        assert_eq!(text, "hello there");
        assert_eq!(serde_json::to_string(&text).unwrap(), r#""hello there""#);
        let read: Text = serde_json::from_str(r#""hello there""#).unwrap();
        assert_eq!(read, text);
    }

    /// Every way in sanitizes with the feature, and none without it, but for
    /// what the program itself says.
    #[test]
    fn sanitizes_only_with_langsan() {
        const RAW: &str = "a\r\nb";
        let expected = if cfg!(feature = "langsan") {
            "a[1 BYTES SANITIZED]\nb"
        } else {
            RAW
        };
        assert_eq!(Text::from(RAW), expected);
        assert_eq!(Text::from(RAW.to_string()), expected);
        assert_eq!(Text::from(Cow::Borrowed(RAW)), expected);
        assert_eq!(
            serde_json::from_str::<Text>(r#""a\r\nb""#).unwrap(),
            expected
        );
        let mut pushed = Text::default();
        pushed.push_str(RAW);
        assert_eq!(pushed, expected);
        assert_eq!(Text::from_static(RAW), RAW);
    }
}
