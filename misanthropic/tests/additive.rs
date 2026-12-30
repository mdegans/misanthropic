//! Cargo adds features up, so what one crate in a build turns on, all of them
//! get. A feature may therefore add to the API, but not take away or change a
//! type: that breaks a crate that never heard of the feature.
//!
//! This file has no `cfg` on purpose. It is one such crate, and has to compile,
//! and mean the same, with every set of features: `just test` builds it with
//! all, the default and none, and CI with each. Put here what a feature could
//! take away.

use std::borrow::Cow;

use misanthropic::{
    Text,
    prompt::message::{Block, Content, Message, UserMessage},
};

/// Same type with `langsan` and without it, `const` included.
#[test]
fn text_is_one_type() {
    const HELLO: Block = Block::const_text("hello");

    let Block::Text { text, .. } = HELLO else {
        unreachable!("it was made as one")
    };
    let mut text: Text = text;
    text.push_str(" there");
    assert_eq!(text, "hello there");
    assert_eq!(text.len(), 11);

    let block = Block::Text {
        text: Cow::Borrowed("hello there").into(),
        citations: None,
        cache_control: None,
    };
    let Block::Text { text: other, .. } = &block else {
        unreachable!("it was made as one")
    };
    assert_eq!(other, &text);

    let owned: String = text.clone().into_owned();
    let cow: Cow<'static, str> = text.into();
    assert_eq!(owned, cow);
    // What was a `Cow` is still taken for one.
    let _: Content = cow.into();
}

/// They went with the `markdown` feature.
#[test]
fn constants_are_there() {
    assert_eq!(Message::HEADING, "### ");
    assert_eq!(UserMessage::HEADING, "### ");
    assert_eq!(Content::SEP, "\n\n");
}

/// Each has another `Display` with `markdown`, but has one.
#[test]
fn content_can_be_displayed() {
    fn displayed(value: impl std::fmt::Display) -> String {
        value.to_string()
    }
    let message =
        Message::from((misanthropic::prompt::message::Role::User, "hello"));
    assert!(displayed(Block::text("hello")).contains("hello"));
    assert!(displayed(&message.content).contains("hello"));
    assert!(displayed(&message).contains("hello"));
}
