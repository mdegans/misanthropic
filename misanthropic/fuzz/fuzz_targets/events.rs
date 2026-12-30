//! A recording of events, however broken, gives the same items when it is
//! recorded again, and never panics on its way to a message or onto a prompt.
#![no_main]
use futures::{
    AsyncWrite, StreamExt,
    executor::block_on,
    task::{Context, Poll},
};
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::{
    Prompt,
    prompt::{TurnOrderError, message::Block},
    response,
    stream::{Delta, Error, Event, FilterExt, Stream},
};
use misanthropic_fuzz::{saved, seat};
use std::{
    io,
    pin::Pin,
    sync::{Arc, Mutex},
};

/// A file that takes a few bytes at a time.
#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl AsyncWrite for Sink {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let taken = bytes.len().min(61);
        self.0.lock().unwrap().extend_from_slice(&bytes[..taken]);
        Poll::Ready(Ok(taken))
    }

    fn poll_flush(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Every item of a stream, shown. An error's text is made from what the server
/// sent, too.
fn shown<S: FilterExt>(stream: S) -> Vec<String> {
    let items = stream.map(|item| match item {
        Ok(event) => format!("{event:?}"),
        Err(error) => {
            let json = serde_json::to_string(&error).expect("serializes");
            format!("{error} {error:?} {json}")
        }
    });
    block_on(items.collect())
}

type Items = Vec<Result<Event, Error>>;

/// `message` can be saved and read again, unless no prompt takes it because it
/// can't.
fn check_saved(message: &response::Message) {
    let order = Prompt::user("Hi!").seat(message.clone());
    if !matches!(order, Err(TurnOrderError::TooDeep { .. })) {
        saved(message);
    }
}

fn read<S: FilterExt>(stream: S) -> Items {
    block_on(stream.collect())
}

/// One cause, one error: `items`, of a stream that gave `raw`, don't say
/// again and again that a start was lost, nor anything after the stream's end.
fn check_errors(raw: &Items, items: &Items) {
    let shown = |item: &Result<Event, Error>| {
        item.as_ref().err().map(|error| error.to_string())
    };
    // Other errors can be alike, and of two blocks
    let lost_start = |item: &&Result<Event, Error>| {
        shown(item).is_some_and(|error| {
            ["never started", "start was lost", "before message start"]
                .iter()
                .any(|lost| error.contains(lost))
        })
    };
    for pair in items.windows(2) {
        if pair.iter().all(|item| lost_start(&item)) {
            // With the block it is about, which the text can leave out
            let [a, b] = [&pair[0], &pair[1]].map(|item| format!("{item:?}"));
            assert_ne!(a, b, "said twice");
        }
    }
    if let Some(Err(
        Error::Anthropic { .. } | Error::TooLong { .. } | Error::Unfinished,
    )) = raw.last()
    {
        let last = [raw, items].map(|items| items.last().and_then(shown));
        assert_eq!(last[0], last[1], "something after the end");
    }
}

/// Nothing is lost without an error: if there is none, and `raw` is one whole
/// message, all of its text is in the one assembled.
fn check_text(raw: &Items, items: &Items) {
    let mut expected = String::new();
    let mut in_text = None;
    let mut starts = 0;
    for event in raw {
        match event {
            Ok(Event::MessageStart { message }) => {
                starts += 1;
                if !message.inner.content.is_empty() {
                    return;
                }
            }
            Ok(Event::ContentBlockStart {
                index,
                content_block,
            }) => {
                in_text = None;
                if let Block::Text { text, .. } = content_block {
                    in_text = Some(*index);
                    expected += text;
                }
            }
            Ok(Event::ContentBlockDelta {
                index,
                delta: Delta::Text { text },
                ..
            }) if in_text == Some(*index) => expected += text,
            // Not part of the message, or nothing the API sends
            Ok(
                Event::ContentBlockStop {
                    incomplete: Some(true),
                    ..
                }
                | Event::Message { .. }
                | Event::ToolUse { .. }
                | Event::ServerToolUse { .. }
                | Event::McpToolUse { .. },
            )
            | Err(_) => return,
            Ok(_) => {}
        }
    }
    if starts != 1 || items.iter().any(Result::is_err) {
        return;
    }
    let texts = items.iter().flatten().find_map(|event| match event {
        Event::Message { message } => {
            let blocks = message.inner.content.iter();
            Some(blocks.filter_map(|block| match block {
                Block::Text { text, .. } => Some(&**text),
                _ => None,
            }))
        }
        _ => None,
    });
    let text = texts.expect("no error, so a message").collect::<String>();
    assert_eq!(text, expected, "lost without an error");
}

fuzz_target!(|recording: &str| {
    let sink = Sink::default();
    let plain = shown(Stream::replay(recording));
    let taped = shown(Stream::replay(recording).record(sink.clone()));
    assert_eq!(plain, taped, "recording changes what is read");
    let tape = sink.0.lock().unwrap().clone();
    let tape = String::from_utf8(tape).expect("what was read was text");
    assert_eq!(plain, shown(Stream::replay(&tape)), "the tape differs");

    let raw = read(Stream::replay(recording));
    let assembled = read(Stream::replay(recording).with_message());
    check_text(&raw, &assembled);
    for items in [
        &assembled,
        &read(Stream::replay(recording).with_tool_use()),
        &read(Stream::replay(recording).with_json()),
        &read(Stream::replay(recording).with_json().with_message()),
    ] {
        check_errors(&raw, items);
    }
    let _text = block_on(Stream::replay(recording).text().collect::<Vec<_>>());
    shown(Stream::replay(recording).deny_unknown().with_message());
    let mut unfinished = None;
    shown(Stream::replay(recording).with_message_ip(&mut unfinished));
    unfinished.iter().for_each(check_saved);

    // Merged by hand, as far as they go together
    let deltas = Stream::replay(recording).deltas().collect::<Vec<_>>();
    let mut merged: Option<Delta> = None;
    for delta in block_on(deltas).into_iter().flatten() {
        merged = Some(match merged.take() {
            Some(before) => before.merge(delta).unwrap_or_else(|e| e.from),
            None => delta,
        });
    }

    // As a chat does
    let all = Stream::replay(recording).with_json().with_message();
    let mut prompt = Prompt::user("Hi!");
    for event in block_on(all.collect::<Vec<_>>()).into_iter().flatten() {
        let Event::Message { message } = event else {
            continue;
        };
        check_saved(&message);
        let _refused = prompt.resume(&message);
        seat(&mut prompt, message);
    }

    // As it comes
    let mut prompt = Prompt::user("Hi!");
    let _refused = block_on(prompt.extend(Stream::replay(recording)));
    saved(&prompt);
    let mut prompt = Prompt::user("Hi!");
    let calls = Stream::replay(recording).with_tool_use();
    let _refused = block_on(prompt.extend(calls));
    saved(&prompt);
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 0)
});
