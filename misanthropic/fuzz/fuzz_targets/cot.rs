//! Thoughts and speech are pieces of the text, in order, and between them is
//! nothing but tags; with tags that overlap, too.
#![no_main]
use libfuzzer_sys::fuzz_target;
use misanthropic::cot::{
    DEFAULT_END_TAGS, DEFAULT_START_TAGS, ThoughtOrSpeech, ThoughtsAndSpeech,
};
use std::collections::BTreeSet;

/// Start and end tags.
type Tags = (&'static [&'static str], &'static [&'static str]);

const TAGS: [Tags; 8] = [
    (DEFAULT_START_TAGS, DEFAULT_END_TAGS),
    // One inside another
    (&["<t", "<think>", "<thin"], &["t>", "</think>", "k>"]),
    // The same to start and to end
    (&["|", "||"], &["|", "||"]),
    // More than a byte to a character, and characters that share bytes
    (&["é", "思考", "🤔"], &["è", "思", "🤓"]),
    (&["aa"], &["aaa"]),
    (&[], &[]),
    // An empty one, which is in any text and is never found
    (&["", "<a>"], &["</a>", ""]),
    // One without its own end
    (&["<a>", "<b>"], &["</a>"]),
];

fuzz_target!(|input: (u8, &str)| {
    let (which, text) = input;
    let (starts, ends) = TAGS[usize::from(which) % TAGS.len()];
    // Where the next piece can start: more than one place, if tags overlap
    let mut from = BTreeSet::from([0]);
    let after = |from: &BTreeSet<usize>, tags: &[&str]| -> BTreeSet<usize> {
        let ends = from.iter().flat_map(|at| {
            let tags = tags.iter().filter(|tag| text[*at..].starts_with(**tag));
            tags.map(move |tag| at + tag.len())
        });
        ends.chain(from.iter().copied()).collect()
    };
    let pieces = ThoughtsAndSpeech::new_custom(text, starts, ends);
    for (count, piece) in pieces.enumerate() {
        // Each piece uses up a tag, or is speech before one
        assert!(count <= 2 * text.len(), "does not end");
        let said = match &piece {
            ThoughtOrSpeech::Thought(thought) => &*thought.text,
            ThoughtOrSpeech::Speech(speech) => {
                let tag = starts
                    .iter()
                    .filter(|tag| !tag.is_empty())
                    .find(|tag| speech.text.contains(**tag));
                assert_eq!(tag, None, "a thought as speech: {speech:?}");
                &*speech.text
            }
        };
        from = after(&after(&from, ends), starts)
            .into_iter()
            .filter(|at| text[*at..].starts_with(said))
            .map(|at| at + said.len())
            .collect();
        assert!(!from.is_empty(), "{piece:?} is not what comes next");
    }
    let ended = after(&from, ends).contains(&text.len());
    assert!(ended, "the end is left out: read to {from:?}");
});
