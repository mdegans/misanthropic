//! Server-Sent Events: the wire format under [`Client::stream`].
//!
//! [`events`] turns a stream of byte chunks into a stream of [`Event`]s;
//! [`Parser`] does the same for chunks pushed by hand. Both follow the [WHATWG
//! rules] for reading an event stream.
//!
//! [`Client::stream`]: crate::Client::stream
//! [WHATWG rules]: <https://html.spec.whatwg.org/multipage/server-sent-events.html#event-stream-interpretation>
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
)] // What it reads comes from the network: nothing here may panic
use futures::{Stream, StreamExt};
use std::{sync::Arc, time::Duration};

/// One event, as dispatched by its blank line. Not to be confused with
/// [`stream::Event`](crate::stream::Event), which is parsed from the
/// [`data`](Self::data).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// The event type, `message` if the event named none.
    pub event: String,
    /// The `data` lines, joined with `\n`.
    pub data: String,
    /// The stream's last event id: this event's, or else the last one before
    /// it. Empty if there is none.
    ///
    /// Shared, not copied: a short stream can hold very many events, and one
    /// long id.
    pub id: Arc<str>,
    /// The reconnection time, if sent with this event. One sent without any
    /// `data` makes no event, and is not reported.
    pub retry: Option<Duration>,
}

/// Incremental parser: [`push`](Self::push) chunks, take whole [`Event`]s.
///
/// Chunks may split the stream anywhere, inside a character or a `\r\n` too.
/// Invalid UTF-8 is replaced with U+FFFD. An event still unfinished when the
/// stream ends is dropped with the parser. A line, and an event, may be of any
/// length: cap an untrusted stream before it gets here.
#[derive(Debug, Default)]
pub struct Parser {
    /// The current line so far. Bytes, since a chunk can end mid-character.
    line: Vec<u8>,
    /// The last byte was `\r`, so a `\n` now ends the same line.
    after_cr: bool,
    /// The first line, the only one a byte order mark can start, has ended.
    started: bool,
    /// The event so far. The `id` outlives it.
    event: Event,
}

impl Parser {
    /// The [`Event`]s that `bytes` complete, in order.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        // Each piece is a line with its ending, except that the last may have
        // none yet
        for piece in bytes.split_inclusive(|b| matches!(b, b'\r' | b'\n')) {
            // The rest of a `\r\n`, whose `\r` has ended the line
            if std::mem::take(&mut self.after_cr) && piece == b"\n" {
                continue;
            }
            match piece.split_last() {
                Some((end @ (b'\r' | b'\n'), line)) => {
                    self.line.extend_from_slice(line);
                    self.after_cr = *end == b'\r';
                    events.extend(self.end_line());
                }
                _ => self.line.extend_from_slice(piece),
            }
        }
        events
    }

    /// Read the finished line; a blank one dispatches the event.
    fn end_line(&mut self) -> Option<Event> {
        let mut buffer = std::mem::take(&mut self.line);
        let line = match std::mem::replace(&mut self.started, true) {
            true => buffer.as_slice(),
            false => buffer.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&buffer),
        };
        let event = match line.is_empty() {
            true => self.dispatch(),
            false => {
                self.field(&String::from_utf8_lossy(line));
                None
            }
        };
        // Keep the allocation for the next line
        buffer.clear();
        self.line = buffer;
        event
    }

    /// Apply a line to the event. A comment is a field with no name, ignored
    /// like any unknown one.
    fn field(&mut self, line: &str) {
        let (name, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match name {
            "event" => self.event.event = value.into(),
            "data" => {
                self.event.data.push_str(value);
                self.event.data.push('\n');
            }
            "id" if !value.contains('\0') => self.event.id = value.into(),
            // Digits only: `parse` alone would take a sign
            "retry" if value.bytes().all(|b| b.is_ascii_digit()) => {
                if let Ok(ms) = value.parse() {
                    self.event.retry = Some(Duration::from_millis(ms));
                }
            }
            _ => {}
        }
    }

    /// The event so far, unless it has no data. Starts the next one.
    fn dispatch(&mut self) -> Option<Event> {
        let next = Event {
            id: self.event.id.clone(),
            ..Default::default()
        };
        let mut event = std::mem::replace(&mut self.event, next);
        // The `\n` after the last `data` line, if there was one
        event.data.pop()?;
        if event.event.is_empty() {
            event.event = "message".into();
        }
        Some(event)
    }
}

/// The [`Event`]s in a stream of byte chunks, such as
/// [`reqwest::Response::bytes_stream`]. The stream's own errors pass through;
/// parsing adds none.
pub fn events<S, B, E>(bytes: S) -> impl Stream<Item = Result<Event, E>>
where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
{
    let mut parser = Parser::default();
    bytes.fuse().flat_map(move |chunk| {
        futures::stream::iter(match chunk {
            Ok(chunk) => {
                parser.push(chunk.as_ref()).into_iter().map(Ok).collect()
            }
            Err(error) => vec![Err(error)],
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(data: &str) -> Event {
        Event {
            event: "message".into(),
            data: data.into(),
            ..Default::default()
        }
    }

    fn read<'a>(chunks: impl IntoIterator<Item = &'a [u8]>) -> Vec<Event> {
        let mut parser = Parser::default();
        chunks.into_iter().flat_map(|c| parser.push(c)).collect()
    }

    /// `wire` reads as `expected` whole, cut in two at every byte, and a byte
    /// at a time with empty chunks between.
    #[track_caller]
    fn check(wire: impl AsRef<[u8]>, expected: &[Event]) {
        let wire = wire.as_ref();
        assert_eq!(read([wire]), expected, "whole");
        for at in 0..=wire.len() {
            let (a, b) = wire.split_at(at);
            assert_eq!(read([a, b]), expected, "cut at byte {at}");
        }
        let bytes = wire.chunks(1).flat_map(|byte| [byte, &[]]);
        assert_eq!(read(bytes), expected, "a byte at a time");
    }

    #[test]
    fn data() {
        check("data: Hello, world!\n\n", &[message("Hello, world!")]);
        check(
            "data: Hello,\ndata: world!\n\n",
            &[message("Hello,\nworld!")],
        );
        check(
            "data: Hello,\n\ndata: world!\n\n",
            &[message("Hello,"), message("world!")],
        );
        // One leading space is the format's; the rest, and later colons, are
        // the value's
        check("data:  a: b \n\n", &[message(" a: b ")]);
    }

    /// The examples in the specification.
    #[test]
    fn spec_examples() {
        check(
            "data: This is the first message.\n\n\
             data: This is the second message, it\n\
             data: has two lines.\n\n\
             data: This is the third message.\n\n",
            &[
                message("This is the first message."),
                message("This is the second message, it\nhas two lines."),
                message("This is the third message."),
            ],
        );
        let named = |event: &str, data: &str| Event {
            event: event.into(),
            ..message(data)
        };
        check(
            "event: add\ndata: 73857293\n\n\
             event: remove\ndata: 2153\n\n\
             event: add\ndata: 113411\n\n",
            &[
                named("add", "73857293"),
                named("remove", "2153"),
                named("add", "113411"),
            ],
        );
        check(
            "data: YHOO\ndata: +2\ndata: 10\n\n",
            &[message("YHOO\n+2\n10")],
        );
        check(
            ": test stream\n\n\
             data: first event\nid: 1\n\n\
             data:second event\nid\n\n\
             data:  third event\n\n",
            &[
                Event {
                    id: "1".into(),
                    ..message("first event")
                },
                message("second event"),
                message(" third event"),
            ],
        );
        // The last block has no blank line after it
        check(
            "data\n\ndata\ndata\n\ndata:\n",
            &[message(""), message("\n")],
        );
        check(
            "data:test\n\ndata: test\n\n",
            &[message("test"), message("test")],
        );
    }

    /// RUSTSEC-2026-0733: a parser that cut one byte off a three-byte mark
    /// panicked here.
    #[test]
    fn a_leading_byte_order_mark_is_skipped() {
        check("\u{feff}data: a\n\n", &[message("a")]);
        check("\u{feff}\n\ndata: a\n\n", &[message("a")]);
        check("\u{feff}", &[]);
        // Only one, and only at the start: any other is part of a name
        check("\u{feff}\u{feff}data: a\n\ndata: b\n\n", &[message("b")]);
        check("\n\u{feff}data: a\n\ndata: b\n\n", &[message("b")]);
        // Two of its three bytes are not a mark
        check(b"\xEF\xBBdata: a\n\ndata: b\n\n", &[message("b")]);
    }

    #[test]
    fn every_line_ending() {
        for end in ["\n", "\r", "\r\n"] {
            check(
                ["data: a", "data: b", "", "data: c", "", ""].join(end),
                &[message("a\nb"), message("c")],
            );
        }
        check(
            "data: a\r\ndata: b\rdata: c\n\r\ndata: d\n\r",
            &[message("a\nb\nc"), message("d")],
        );
    }

    /// A `\r` ends its line at once, not when the next byte shows whether a
    /// `\n` follows: the server may send nothing more for a while.
    #[test]
    fn a_carriage_return_dispatches_without_waiting() {
        let mut parser = Parser::default();
        assert_eq!(parser.push(b"data: a\r\n\r"), [message("a")]);
        assert_eq!(parser.push(b"\ndata: b\r\r"), [message("b")]);
    }

    #[test]
    fn characters_split_across_chunks() {
        check(
            "data: 👍é\n\ndata: 👍\n\n",
            &[message("👍é"), message("👍")],
        );
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        check(
            b"data: \xFF ok\n\ndata: \xF0\x9F\n\ndata: b\n\n",
            &[message("\u{fffd} ok"), message("\u{fffd}"), message("b")],
        );
    }

    #[test]
    fn comments_and_unknown_fields_are_ignored() {
        check(
            ": keep-alive\n\n:\n\ndata: a\n:data: no\nfoo: bar\nDATA: no\n \
             data: no\ndata: b\n\n",
            &[message("a\nb")],
        );
    }

    #[test]
    fn an_id_lasts_until_the_next() {
        let with_id = |id: &str, data: &str| Event {
            id: id.into(),
            ..message(data)
        };
        check(
            "id: 1\ndata: a\n\ndata: b\n\nid: n\0ul\ndata: c\n\n\
             id: 2\n\ndata: d\n\nid:\ndata: e\n\n",
            &[
                with_id("1", "a"),
                with_id("1", "b"),
                // An id with a NUL is ignored
                with_id("1", "c"),
                // One without data makes no event, but still counts
                with_id("2", "d"),
                with_id("", "e"),
            ],
        );
    }

    /// Copying it would let a small stream fill the memory.
    #[test]
    fn events_share_their_id() {
        let events = read([b"id: 1\ndata: a\n\ndata: b\n\n".as_slice()]);
        assert!(matches!(
            events.as_slice(),
            [a, b] if Arc::ptr_eq(&a.id, &b.id)
        ));
    }

    #[test]
    fn retry_is_digits_only() {
        let retry = |ms, data: &str| Event {
            retry: Some(Duration::from_millis(ms)),
            ..message(data)
        };
        check(
            "retry: 3000\ndata: a\n\ndata: b\n\nretry:0\ndata: c\n\n",
            &[retry(3000, "a"), message("b"), retry(0, "c")],
        );
        for bad in ["", "+5", "-5", "5s", "5 ", "99999999999999999999999"] {
            check(format!("retry: {bad}\ndata: a\n\n"), &[message("a")]);
        }
    }

    /// Without data there is no event, and its name and retry go with it.
    #[test]
    fn no_data_no_event() {
        check("event: x\nretry: 1\n\ndata: a\n\n", &[message("a")]);
    }

    #[test]
    fn an_unfinished_event_is_dropped() {
        check("data: a\n\ndata: b", &[message("a")]);
        check("data: a\n\ndata: b\n", &[message("a")]);
        check(b"data: a\n\ndata: \xF0\x9F", &[message("a")]);
        check("", &[]);
    }

    /// An error passes through where it happened, and what follows it is
    /// still read.
    #[tokio::test]
    async fn stream_errors_pass_through() {
        let chunks = [Ok("data: a\n\nda"), Err("reset"), Ok("ta: b\n\n")];
        let events: Vec<_> =
            events(futures::stream::iter(chunks)).collect().await;
        assert_eq!(events, [Ok(message("a")), Err("reset"), Ok(message("b"))]);
    }
}
