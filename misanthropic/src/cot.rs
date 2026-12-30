//! Basic support for parsing chain of thought within XML tags. Nested tags are
//! not supported. Bring the [`Thinkable`] trait into scope to use the methods
//! provided by this module.
//!
//! <div class="warning">
//!
//! **Don't use this with Anthropic's models.** It is from before they had
//! thinking of their own. A prompt that asks Claude to write its reasoning in
//! the reply, in tags or not, can be declined by a safety classifier
//! ([`RefusalCategory::ReasoningExtraction`]). Use [`Prompt::thinking`].
//!
//! </div>
//!
//! It is for the text of models on other servers, some of which write their
//! thoughts in it. The API's own thinking blocks ([`Block::Thought`]) are not
//! looked at, here or by [`Thinkable`].
//!
//! [`RefusalCategory::ReasoningExtraction`]: crate::response::RefusalCategory::ReasoningExtraction
//! [`Prompt::thinking`]: crate::Prompt::thinking
use std::borrow::Cow;

use derive_more::derive::Deref;

use crate::prompt::{
    Message,
    message::{Block, Content},
};

/// Supported start tags for [`Thought`]s.
pub const DEFAULT_START_TAGS: &[&str] =
    &["<thinking>", "<think>", "<inner-voice>", "<thought>"];
/// Supported end tags for [`Thought`]s.
pub const DEFAULT_END_TAGS: &[&str] =
    &["</thinking>", "</think>", "</inner-voice>", "</thought>"];

/// Contents of a `<thinking>` element.
#[derive(Debug, Clone, Deref, derive_more::Display)]
#[display("{text}")]
pub struct Thought {
    /// The text inside a thinking element.
    pub text: Cow<'static, str>,
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for Thought {
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        Box::new(pulldown_cmark::Parser::new_ext(
            self.text.as_ref(),
            options.inner,
        ))
    }
}

/// Content outside thinking elements.
#[derive(Debug, Clone, Deref, derive_more::Display)]
#[display("{text}")]
pub struct Speech {
    /// The text outside thinking elements.
    pub text: Cow<'static, str>,
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for Speech {
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        Box::new(pulldown_cmark::Parser::new_ext(
            self.text.as_ref(),
            options.inner,
        ))
    }
}

/// Either a [`Thought`] or [`Speech`].
#[derive(Debug, Clone, derive_more::IsVariant)]
pub enum ThoughtOrSpeech {
    /// An Assistant [`Thought`].
    Thought(Thought),
    /// [`Speech`] intended for the user.
    Speech(Speech),
}

impl ThoughtOrSpeech {
    fn thought(text: &str) -> Self {
        Self::Thought(Thought {
            text: text.to_owned().into(),
        })
    }

    fn speech(text: &str) -> Self {
        Self::Speech(Speech {
            text: text.to_owned().into(),
        })
    }

    /// Consumes the [`ThoughtOrSpeech`] and returns the [`Thought`] if it is a
    /// [`Thought`].
    pub fn into_thought(self) -> Option<Thought> {
        match self {
            ThoughtOrSpeech::Thought(thought) => Some(thought),
            _ => None,
        }
    }

    /// Consumes the [`ThoughtOrSpeech`] and returns the [`Speech`] if it is a
    /// [`Speech`].
    pub fn into_speech(self) -> Option<Speech> {
        match self {
            ThoughtOrSpeech::Speech(speech) => Some(speech),
            _ => None,
        }
    }
}

/// An iterator over [`ThoughtOrSpeech`]es.
///
/// So as not to leak a thought, a start tag that is never closed makes all
/// after it a [`Thought`], and an end tag that was never opened all before it,
/// back to the last tag.
///
/// It reads the text once for each tag, however many of them there are.
pub struct ThoughtsAndSpeech<'a> {
    /// The text still to come.
    rest: &'a str,
    /// The start tags for thoughts.
    start_tags: Tags,
    /// The end tags for thoughts.
    end_tags: Tags,
}

impl<'a> ThoughtsAndSpeech<'a> {
    /// Create a new [`ThoughtsAndSpeech`] iterator.
    pub fn new(text: &'a str) -> Self {
        Self::new_custom(text, DEFAULT_START_TAGS, DEFAULT_END_TAGS)
    }

    /// Create a new [`ThoughtsAndSpeech`] iterator with custom start and end
    /// tags. A start tag goes with the end tag at the same place in the other
    /// list; one that has none ends at any end tag. An empty tag is never
    /// found.
    pub fn new_custom(
        text: &'a str,
        start_tags: &'static [&'static str],
        end_tags: &'static [&'static str],
    ) -> Self {
        Self {
            rest: text,
            start_tags: Tags::new(start_tags),
            end_tags: Tags::new(end_tags),
        }
    }
}

/// Tags to look for in a text that only gets shorter, from its start. Where
/// each was found is kept until the text is past it, so that no part of the
/// text is searched twice for the same tag.
struct Tags(Vec<Tag>);

struct Tag {
    text: &'static str,
    /// Where it is next, as the length of the text from there on: that stays
    /// the same as the text gets shorter. `None` if there is no more of it.
    next: Option<usize>,
}

impl Tags {
    fn new(tags: &[&'static str]) -> Self {
        let tag = |text: &&'static str| Tag {
            text,
            // Longer than any text: not yet looked for.
            next: Some(usize::MAX),
        };
        Self(tags.iter().map(tag).collect())
    }

    /// `text` around the first of the tags in it: what comes before the tag,
    /// which one it is, and what comes after.
    fn split<'a>(
        &mut self,
        text: &'a str,
    ) -> Option<(&'a str, usize, &'a str)> {
        self.0
            .iter_mut()
            .enumerate()
            .filter_map(|(i, tag)| {
                let (before, after) = tag.split(text)?;
                Some((before, i, after))
            })
            .min_by_key(|(before, ..)| before.len())
    }

    /// `text` around the first of the tag at place `i` in the list.
    fn split_at<'a>(
        &mut self,
        i: usize,
        text: &'a str,
    ) -> Option<(&'a str, &'a str)> {
        self.0.get_mut(i)?.split(text)
    }
}

impl Tag {
    fn split<'a>(&mut self, text: &'a str) -> Option<(&'a str, &'a str)> {
        if self.next? > text.len() {
            self.next = text
                .split_once(self.text)
                // Found everywhere, an empty one would never let the text end.
                .filter(|_| !self.text.is_empty())
                .and_then(|(before, _)| text.len().checked_sub(before.len()));
        }
        let before = text.len().checked_sub(self.next?)?;
        let (before, found) = text.split_at_checked(before)?;
        Some((before, found.strip_prefix(self.text)?))
    }
}

impl<'a> Iterator for ThoughtsAndSpeech<'a> {
    type Item = ThoughtOrSpeech;

    fn next(&mut self) -> Option<Self::Item> {
        let rest = self.rest;
        if rest.is_empty() {
            return None;
        }

        let end = self.end_tags.split(rest);
        // An end tag that comes before the next start tag lost its own.
        let start = self.start_tags.split(rest).filter(|(before, ..)| {
            end.is_none_or(|(thought, ..)| before.len() <= thought.len())
        });

        let (item, rest) = match (start, end) {
            (Some(("", i, after)), _) => {
                // A thought ends with its own kind of end tag. If the agent
                // closed it with another kind, the next one will do. If it
                // forgot to, the rest is a thought: we don't want to leak one.
                let (thought, after) = self
                    .end_tags
                    .split_at(i, after)
                    .or_else(|| {
                        let (thought, _, after) = self.end_tags.split(after)?;
                        Some((thought, after))
                    })
                    .unwrap_or((after, ""));
                (ThoughtOrSpeech::thought(thought), after)
            }
            // Speech up to a start tag, which is next. It is a prefix of the
            // text, so the default is never used.
            (Some((speech, ..)), _) => (
                ThoughtOrSpeech::speech(speech),
                rest.strip_prefix(speech).unwrap_or_default(),
            ),
            // An end tag, but no start tag. Everything up to it is a thought
            // (same rationale as above).
            (_, Some((thought, _, after))) => {
                (ThoughtOrSpeech::thought(thought), after)
            }
            // No tags. The entire text is speech.
            (_, None) => (ThoughtOrSpeech::speech(rest), ""),
        };
        self.rest = rest;
        Some(item)
    }
}

/// A trait for types containing [`Thought`]s and [`Speech`], in their
/// [`Block::Text`]s. Other blocks have neither.
pub trait Thinkable {
    /// Return an iterator of [`ThoughtOrSpeech`] with custom start and end
    /// tags.
    fn thoughts_and_speech_custom(
        &self,
        start_tags: &'static [&'static str],
        end_tags: &'static [&'static str],
    ) -> Box<dyn Iterator<Item = ThoughtOrSpeech> + '_>;

    /// Return an iterator of [`ThoughtOrSpeech`] with default start and end
    /// tags.
    fn thoughts_and_speech(
        &self,
    ) -> impl Iterator<Item = ThoughtOrSpeech> + '_ {
        self.thoughts_and_speech_custom(DEFAULT_START_TAGS, DEFAULT_END_TAGS)
    }

    /// Return an iterator of [`Thought`]s with default start and end tags.
    fn thoughts(&self) -> impl Iterator<Item = Thought> + '_ {
        self.thoughts_and_speech()
            .filter_map(ThoughtOrSpeech::into_thought)
    }

    /// Return an iterator of [`Thought`]s with custom start and end tags.
    fn thoughts_custom(
        &self,
        start_tags: &'static [&'static str],
        end_tags: &'static [&'static str],
    ) -> impl Iterator<Item = Thought> + '_ {
        self.thoughts_and_speech_custom(start_tags, end_tags)
            .filter_map(ThoughtOrSpeech::into_thought)
    }

    /// Return an iterator of [`Speech`]es with default start and end tags.
    fn speech(&self) -> impl Iterator<Item = Speech> + '_ {
        self.thoughts_and_speech()
            .filter_map(ThoughtOrSpeech::into_speech)
    }

    /// Return an iterator of [`Speech`]es with custom start and end tags.
    fn speech_custom(
        &self,
        start_tags: &'static [&'static str],
        end_tags: &'static [&'static str],
    ) -> impl Iterator<Item = Speech> + '_ {
        self.thoughts_and_speech_custom(start_tags, end_tags)
            .filter_map(ThoughtOrSpeech::into_speech)
    }
}

impl Thinkable for Block {
    /// Get an iterator over the thoughts and speech in the block with custom
    /// start and end tags.
    fn thoughts_and_speech_custom(
        &self,
        start_tags: &'static [&'static str],
        end_tags: &'static [&'static str],
    ) -> Box<dyn Iterator<Item = ThoughtOrSpeech> + '_> {
        match self {
            Block::Text { text, .. } => Box::new(Box::new(
                ThoughtsAndSpeech::new_custom(text, start_tags, end_tags),
            )),
            _ => Box::new(std::iter::empty()),
        }
    }
}

impl Thinkable for Content {
    /// Get an iterator over the thoughts and speech in the content with custom
    /// start and end tags.
    fn thoughts_and_speech_custom(
        &self,
        start_tags: &'static [&'static str],
        end_tags: &'static [&'static str],
    ) -> Box<dyn Iterator<Item = ThoughtOrSpeech> + '_> {
        Box::new(self.iter().flat_map(move |block| {
            block.thoughts_and_speech_custom(start_tags, end_tags)
        }))
    }
}

impl Thinkable for Message {
    /// Get an iterator over the thoughts and speech in the message with custom
    /// start and end tags.
    fn thoughts_and_speech_custom(
        &self,
        start_tags: &'static [&'static str],
        end_tags: &'static [&'static str],
    ) -> Box<dyn Iterator<Item = ThoughtOrSpeech> + '_> {
        self.content
            .thoughts_and_speech_custom(start_tags, end_tags)
    }
}

#[cfg(feature = "markdown")]
impl crate::markdown::ToMarkdown for ThoughtOrSpeech {
    fn markdown_events_custom(
        &self,
        options: crate::markdown::Options,
    ) -> Box<dyn Iterator<Item = pulldown_cmark::Event<'_>> + '_> {
        use pulldown_cmark::{Event, HeadingLevel::H5, Tag, TagEnd};

        let h = options.heading_level.unwrap_or(H5);
        let variant_name = match self {
            ThoughtOrSpeech::Thought(_) => "thought",
            ThoughtOrSpeech::Speech(_) => "speech",
        };
        let variant_name_capitalized = match self {
            ThoughtOrSpeech::Thought(_) => stringify!(Thought),
            ThoughtOrSpeech::Speech(_) => stringify!(Speech),
        };
        let markdown_parsed_text: Box<dyn Iterator<Item = Event> + '_> =
            match self {
                ThoughtOrSpeech::Speech(speech) => {
                    speech.markdown_events_custom(options)
                }
                ThoughtOrSpeech::Thought(thought) => {
                    thought.markdown_events_custom(options)
                }
            };
        let header: Box<dyn Iterator<Item = Event> + '_> = Box::new(
            [
                Event::Start(Tag::Heading {
                    level: h,
                    id: None,
                    classes: if options.attrs {
                        vec![variant_name.into()]
                    } else {
                        vec![]
                    },
                    attrs: vec![],
                }),
                Event::Text(variant_name_capitalized.into()),
                Event::End(TagEnd::Heading(h)),
            ]
            .into_iter(),
        );

        Box::new(header.chain(markdown_parsed_text))
    }
}

#[cfg(test)]
mod tests {
    use crate::prompt::{self, message::Role};
    #[cfg(feature = "html")]
    use {crate::html::ToHtml, std::fmt::Write};

    use super::*;

    #[test]
    fn test_thoughts() {
        let message: prompt::Message = (
            Role::Assistant,
            "<thinking>Oh dear, it's this schmuck again :/</thinking>It's a pleasure to hear from you again, dear user!<thinking>That was sarcasm.</thinking>Such a treat!",
        ).into();

        let thoughts = message.thoughts().collect::<Vec<_>>();

        assert_eq!(thoughts.len(), 2);
        assert_eq!(thoughts[0].text, "Oh dear, it's this schmuck again :/");
        assert_eq!(thoughts[1].text, "That was sarcasm.");

        let speech = message.speech().collect::<Vec<_>>();

        assert_eq!(speech.len(), 2);
        assert_eq!(
            speech[0].text,
            "It's a pleasure to hear from you again, dear user!"
        );
        assert_eq!(speech[1].text, "Such a treat!");

        // Test with no matching end tag (we consider the rest of the text as a
        // thought).
        let message: prompt::Message = (
            Role::Assistant,
            "Welcome to customer support at Amazon!<thinking>Oh dear, it's this schmuck again :/</thniking>It's a pleasure to hear from you again, dear user!<thinking>That was sarcasm."
        ).into();

        let thoughts = message.thoughts().collect::<Vec<_>>();
        assert_eq!(thoughts.len(), 1);
        assert_eq!(
            thoughts[0].text,
            "Oh dear, it's this schmuck again :/</thniking>It's a pleasure to hear from you again, dear user!<thinking>That was sarcasm."
        );

        // Test with A non-text block
        let tool_result = Block::ToolResult {
            result: crate::tool::Result::new("blablak", "blabla"),
        };

        assert_eq!(tool_result.thoughts().count(), 0);
    }

    /// No thought is returned as speech, whichever tags the agent mixes or
    /// forgets.
    #[test]
    fn mixed_tags_do_not_leak_thoughts() {
        for (text, thoughts, speech) in [
            (
                "<think>a</think>hi<thinking>b</thinking>bye",
                &["a", "b"][..],
                &["hi", "bye"][..],
            ),
            // Its start tag is missing, with another thought after it.
            ("a</think>hi<think>b</think>", &["a", "b"], &["hi"]),
            ("a</thinking>hi<think>b</think>", &["a", "b"], &["hi"]),
            // Another kind of tag inside is part of the thought.
            (
                "<think>a <thinking>b</thinking> c</think>hi",
                &["a <thinking>b</thinking> c"],
                &["hi"],
            ),
            // Closed with another kind.
            ("<think>a</thinking>hi", &["a"], &["hi"]),
        ] {
            let message: prompt::Message = (Role::Assistant, text).into();
            let texts: Vec<_> =
                message.thoughts().map(|t| t.text.into_owned()).collect();
            assert_eq!(texts, thoughts, "{text}");
            let texts: Vec<_> =
                message.speech().map(|s| s.text.into_owned()).collect();
            assert_eq!(texts, speech, "{text}");
        }
    }

    /// How it was done with indices before 1.0, which panicked for some tags a
    /// caller can choose, but not for the default ones.
    fn with_indices(text: &str) -> Vec<(bool, String)> {
        let mut found = vec![];
        let mut index = 0;
        while index < text.len() {
            let rest = &text[index..];
            let next = |tags: &[&'static str]| {
                tags.iter()
                    .enumerate()
                    .filter_map(|(i, &tag)| {
                        rest.find(tag).map(|at| (at, i, tag))
                    })
                    .min_by_key(|(at, ..)| *at)
            };
            let start = next(DEFAULT_START_TAGS);
            let own =
                start.filter(|(at, ..)| *at == 0).and_then(|(_, i, _)| {
                    let tag = DEFAULT_END_TAGS[i];
                    rest.find(tag).map(|at| (at, tag))
                });
            let end = own.or_else(|| {
                next(DEFAULT_END_TAGS).map(|(at, _, tag)| (at, tag))
            });
            let start = start
                .map(|(at, _, tag)| (at, tag))
                .filter(|(at, _)| end.is_none_or(|(end, _)| *at < end));
            let (is_thought, range, len) = match (start, end) {
                (Some((at @ 1.., _)), _) => (false, 0..at, at),
                (Some((_, tag)), Some((end, end_tag))) => {
                    (true, tag.len()..end, end + end_tag.len())
                }
                (Some((_, tag)), None) => {
                    (true, tag.len()..rest.len(), rest.len())
                }
                (None, Some((end, tag))) => (true, 0..end, end + tag.len()),
                (None, None) => (false, 0..rest.len(), rest.len()),
            };
            found.push((is_thought, rest[range].to_owned()));
            index += len;
        }
        found
    }

    /// Every text of up to `n` of the `parts`.
    fn texts(parts: &[&str], n: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        let mut longest = all.clone();
        for _ in 0..n {
            longest = longest
                .iter()
                .flat_map(|text| parts.iter().map(move |p| text.clone() + p))
                .collect();
            all.extend(longest.iter().cloned());
        }
        all
    }

    #[test]
    fn the_default_tags_split_as_with_indices() {
        let mut parts = vec!["a", "é ", "<", "</think"];
        parts.extend(&DEFAULT_START_TAGS[..3]);
        parts.extend(&DEFAULT_END_TAGS[..3]);
        for text in texts(&parts, 5) {
            let split: Vec<_> = ThoughtsAndSpeech::new(&text)
                .map(|item| match item {
                    ThoughtOrSpeech::Thought(t) => (true, t.text.into_owned()),
                    ThoughtOrSpeech::Speech(s) => (false, s.text.into_owned()),
                })
                .collect();
            assert_eq!(split, with_indices(&text), "{text:?}");
        }
    }

    /// How it was done with a search of all the rest, for every tag, for every
    /// item.
    fn searching_anew(
        mut rest: &str,
        starts: &[&str],
        ends: &[&str],
    ) -> Vec<(bool, String)> {
        fn first<'a>(
            text: &'a str,
            tags: &[&str],
        ) -> Option<(&'a str, usize, &'a str)> {
            tags.iter()
                .enumerate()
                .filter(|(_, tag)| !tag.is_empty())
                .filter_map(|(i, tag)| {
                    let (before, after) = text.split_once(tag)?;
                    Some((before, i, after))
                })
                .min_by_key(|(before, ..)| before.len())
        }

        let mut found = vec![];
        while !rest.is_empty() {
            let end = first(rest, ends);
            let start = first(rest, starts).filter(|(before, ..)| {
                end.is_none_or(|(end, ..)| before.len() <= end.len())
            });
            let (is_thought, text, after) = match (start, end) {
                (Some(("", i, after)), _) => ends
                    .get(i)
                    .and_then(|tag| first(after, &[tag]))
                    .or_else(|| first(after, ends))
                    .map_or((true, after, ""), |(text, _, after)| {
                        (true, text, after)
                    }),
                (Some((text, ..)), _) => (false, text, &rest[text.len()..]),
                (_, Some((text, _, after))) => (true, text, after),
                (_, None) => (false, rest, ""),
            };
            found.push((is_thought, text.to_owned()));
            rest = after;
        }
        found
    }

    /// The bug: every item searched all of the rest for every tag, so this,
    /// three megabytes that a model can write, took minutes.
    #[test]
    fn many_tags_take_one_pass() {
        let n = 200_000;
        // In the second, its own end tag never comes.
        for part in ["<think></think>", "<think></thought>", "a</think>"] {
            let (done, finished) = std::sync::mpsc::channel();
            // In a thread, to not wait for the bug.
            std::thread::spawn(move || {
                let text = part.repeat(n);
                done.send(ThoughtsAndSpeech::new(&text).count()).unwrap();
            });
            let count =
                finished.recv_timeout(std::time::Duration::from_secs(20));
            assert_eq!(count.expect("in time"), n, "{part}");
        }
    }

    /// Empty tags, tags that overlap or are the same, that split a character's
    /// neighbours, and lists of different lengths.
    #[test]
    fn any_tags_do() {
        type Tags = &'static [&'static str];
        let lists: [Tags; 9] = [
            &[],
            &[""],
            &["a"],
            &["aa", "a"],
            &["", "ab"],
            &["ba", "é"],
            &["aba"],
            &["é", "éa", ""],
            &["b", "", "bé"],
        ];
        for text in texts(&["a", "b", "é"], 6) {
            for (start, end) in
                lists.iter().flat_map(|s| lists.iter().map(move |e| (s, e)))
            {
                let case = format!("{text:?} {start:?} {end:?}");
                // Each takes some of the text, so there can't be more.
                let most = text.len() + 1;
                let items: Vec<_> =
                    ThoughtsAndSpeech::new_custom(&text, start, end)
                        .take(most)
                        .collect();
                assert!(items.len() < most, "{case}");
                let items: Vec<_> = items
                    .into_iter()
                    .map(|item| match item {
                        ThoughtOrSpeech::Thought(t) => (true, t.to_string()),
                        ThoughtOrSpeech::Speech(s) => (false, s.to_string()),
                    })
                    .collect();
                assert_eq!(items, searching_anew(&text, start, end), "{case}");
            }
        }
    }

    /// Where the old indices would have been out of order, and a tag that both
    /// starts and ends.
    #[test]
    fn tags_that_overlap_split_in_order() {
        for (text, start, end, thoughts, speech) in [
            ("<<a b<a c", "<<a", "<a", &[" b"][..], &[" c"][..]),
            ("hi|a|bye", "|", "|", &["a"], &["hi", "bye"]),
            ("hi", "", "", &[], &["hi"]),
        ] {
            let message: prompt::Message = (Role::Assistant, text).into();
            let (start, end): (&[_], &[_]) =
                (vec![start].leak(), vec![end].leak());
            let texts: Vec<_> = message
                .thoughts_custom(start, end)
                .map(|t| t.text.into_owned())
                .collect();
            assert_eq!(texts, thoughts, "{text}");
            let texts: Vec<_> = message
                .speech_custom(start, end)
                .map(|s| s.text.into_owned())
                .collect();
            assert_eq!(texts, speech, "{text}");
        }
    }

    #[test]
    fn test_thoughts_custom() {
        let message: prompt::Message = (
            Role::Assistant,
            "<snark>Oh dear, it's this schmuck again :/</snark>It's a pleasure to hear from you again, dear user!<snark>That was sarcasm.</snark>"
        ).into();

        let thoughts = message
            .thoughts_custom(&["<snark>"], &["</snark>"])
            .collect::<Vec<_>>();

        assert_eq!(thoughts.len(), 2);
        assert_eq!(thoughts[0].text, "Oh dear, it's this schmuck again :/");
        assert_eq!(thoughts[1].text, "That was sarcasm.");

        let speech = message
            .speech_custom(&["<snark>"], &["</snark>"])
            .collect::<Vec<_>>();

        assert_eq!(speech.len(), 1);
        assert_eq!(
            speech[0].text,
            "It's a pleasure to hear from you again, dear user!"
        );

        // Test with no matching end tag (we consider the rest of the text as a
        // thought)
        let message: prompt::Message = (
            Role::Assistant,
            "<snark>Oh dear, it's this schmuck again :/</snrak>It's a pleasure to hear from you again, dear user!"
        ).into();

        let thoughts = message
            .thoughts_custom(&["<snark>"], &["</snark>"])
            .collect::<Vec<_>>();
        assert_eq!(thoughts.len(), 1);
        assert_eq!(
            thoughts[0].text,
            "Oh dear, it's this schmuck again :/</snrak>It's a pleasure to hear from you again, dear user!"
        );
    }

    #[cfg(feature = "html")]
    fn test_thoughts_and_speech_to_html_helper(text: &str, expected: &str) {
        let message: prompt::Message = (Role::Assistant, text).into();

        // TODO: Make this work, but it's not a priority.
        // assert_eq!(message.thoughts_and_speech().html().as_ref(), expected);

        let mut actual = String::new();
        for thought_or_speech in message.thoughts_and_speech() {
            actual.write_str(&thought_or_speech.html()).unwrap();
        }

        assert_eq!(actual, expected);
    }

    #[cfg(feature = "html")]
    #[test]
    fn test_thoughts_and_speech_to_html() {
        test_thoughts_and_speech_to_html_helper(
            "<thinking>Oh dear, it's this schmuck again :/</thinking>It's a pleasure to hear from you again, dear user!<thinking>That was sarcasm.</thinking>Such a treat!",
            "<h5 class=\"thought\">Thought</h5>\n<p>Oh dear, it's this schmuck again :/</p>\n<h5 class=\"speech\">Speech</h5>\n<p>It's a pleasure to hear from you again, dear user!</p>\n<h5 class=\"thought\">Thought</h5>\n<p>That was sarcasm.</p>\n<h5 class=\"speech\">Speech</h5>\n<p>Such a treat!</p>\n",
        );
    }
}
