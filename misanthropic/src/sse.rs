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
use std::{future::ready, sync::Arc, time::Duration};

/// How many bytes one event can have, unless [`Parser::with_limit`] says
/// otherwise: 512 MiB. A `Client` holds as much of any other answer, unless its
/// `buffer_limit` says otherwise.
///
/// It is there for a server that never ends, not to be met. It is chosen by the
/// largest thing the API can answer with, a [file] of 500 MB, whether that
/// counts in powers of ten or of two. The largest event is far smaller: a block
/// that comes whole, such as a fetched PDF, has to fit in the next request, and
/// a [request] is at most 128 MB.
///
/// [file]: <https://platform.claude.com/docs/en/build-with-claude/files#storage-limits>
/// [request]: <https://platform.claude.com/docs/en/api/overview#request-size-limits>
pub const DEFAULT_LIMIT: usize = 512 * 1024 * 1024;

// The largest file, with MB as the larger of what it can mean.
static_assertions::const_assert!(DEFAULT_LIMIT > 500 * 1024 * 1024);

/// An event was longer than the [`Parser`]'s limit. Nothing of it is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a server-sent event is longer than the limit of {limit} bytes")]
#[non_exhaustive]
pub struct TooLong {
    /// The limit, in bytes.
    pub limit: usize,
}

/// What can go wrong in a stream of [`events`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error<E> {
    /// An error of the byte stream's own. What follows it is still read.
    #[error(transparent)]
    Stream(E),
    /// An event was too long. The stream ends here.
    #[error(transparent)]
    TooLong(#[from] TooLong),
}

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
/// stream ends is dropped with the parser. One that grows longer than the limit
/// ([`DEFAULT_LIMIT`], or that of [`with_limit`](Self::with_limit)) is an error.
#[derive(Debug)]
pub struct Parser {
    /// The current line so far. Bytes, since a chunk can end mid-character.
    line: Vec<u8>,
    /// The last byte was `\r`, so a `\n` now ends the same line.
    after_cr: bool,
    /// The first line, the only one a byte order mark can start, has ended.
    started: bool,
    /// The event so far. The `id` outlives it.
    event: Event,
    /// The most bytes to hold for an event.
    limit: usize,
    /// An event was longer than that.
    failed: bool,
}

impl Default for Parser {
    fn default() -> Self {
        Self::with_limit(DEFAULT_LIMIT)
    }
}

impl Parser {
    /// A parser that takes events of up to `limit` bytes: the name, the data,
    /// the id and the unfinished line together. `usize::MAX` is no limit.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            line: Vec::new(),
            after_cr: false,
            started: false,
            event: Event::default(),
            limit,
            failed: false,
        }
    }

    /// The [`Event`]s that `bytes` complete, in order. If one is [`TooLong`],
    /// that comes last, and is all that any later call returns.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Event, TooLong>> {
        let mut events = Vec::new();
        // Each piece is a line with its ending, except that the last may have
        // none yet
        for piece in bytes.split_inclusive(|b| matches!(b, b'\r' | b'\n')) {
            // The rest of a `\r\n`, whose `\r` has ended the line
            if std::mem::take(&mut self.after_cr) && piece == b"\n" {
                continue;
            }
            let (line, end) = match piece.split_last() {
                Some((end @ (b'\r' | b'\n'), line)) => (line, Some(*end)),
                _ => (piece, None),
            };
            // Before the line is copied
            if self.failed || self.held_with(line) > self.limit {
                let limit = self.limit;
                *self = Self {
                    failed: true,
                    ..Self::with_limit(limit)
                };
                events.push(Err(TooLong { limit }));
                break;
            }
            self.line.extend_from_slice(line);
            if let Some(end) = end {
                self.after_cr = end == b'\r';
                events.extend(self.end_line().map(Ok));
            }
        }
        events
    }

    /// The [`Event`]s in a stream of byte chunks: [`events`], with this
    /// parser's limit.
    pub fn events<S, B, E>(
        mut self,
        bytes: S,
    ) -> impl Stream<Item = Result<Event, Error<E>>>
    where
        S: Stream<Item = Result<B, E>>,
        B: AsRef<[u8]>,
    {
        bytes
            .fuse()
            .flat_map(move |chunk| {
                let events = match chunk {
                    Ok(chunk) => self.push(chunk.as_ref()),
                    Err(error) => {
                        return futures::stream::iter(vec![Some(Err(
                            Error::Stream(error),
                        ))]);
                    }
                };
                // A `None` after the error of a long event ends the stream
                let end = events.last().is_some_and(Result::is_err);
                let events = events
                    .into_iter()
                    .map(|event| Some(event.map_err(Error::from)))
                    .chain(end.then_some(None));
                futures::stream::iter(events.collect::<Vec<_>>())
            })
            .scan((), |_, event| ready(event))
    }

    /// How many bytes the event so far has, with `more` of its current line.
    fn held_with(&self, more: &[u8]) -> usize {
        let Event {
            event, data, id, ..
        } = &self.event;
        [
            event.len(),
            data.len(),
            id.len(),
            self.line.len(),
            more.len(),
        ]
        .into_iter()
        .fold(0, usize::saturating_add)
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
/// [`reqwest::Response::bytes_stream`]. The stream's own errors pass through.
/// An event of more than [`DEFAULT_LIMIT`] bytes ends it in
/// [`Error::TooLong`]; for another limit, see [`Parser::events`].
///
/// A server can go on for as long as it likes with comments, or anything else
/// that makes no event: put a time limit on the wait for one if that matters.
pub fn events<S, B, E>(bytes: S) -> impl Stream<Item = Result<Event, Error<E>>>
where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
{
    Parser::default().events(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;

    fn message(data: &str) -> Event {
        Event {
            event: "message".into(),
            data: data.into(),
            ..Default::default()
        }
    }

    type Read = Result<Event, TooLong>;

    fn read<'a>(chunks: impl IntoIterator<Item = &'a [u8]>) -> Vec<Read> {
        read_with(Parser::default(), chunks)
    }

    fn read_with<'a>(
        mut parser: Parser,
        chunks: impl IntoIterator<Item = &'a [u8]>,
    ) -> Vec<Read> {
        chunks.into_iter().flat_map(|c| parser.push(c)).collect()
    }

    /// `wire` reads as `expected` whole, cut in two at every byte, and a byte
    /// at a time with empty chunks between.
    #[track_caller]
    fn check(wire: impl AsRef<[u8]>, expected: &[Event]) {
        let wire = wire.as_ref();
        let expected: Vec<Read> = expected.iter().cloned().map(Ok).collect();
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
        assert_eq!(parser.push(b"data: a\r\n\r"), [Ok(message("a"))]);
        assert_eq!(parser.push(b"\ndata: b\r\r"), [Ok(message("b"))]);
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
            [Ok(a), Ok(b)] if Arc::ptr_eq(&a.id, &b.id)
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
        let reset = Err(Error::Stream("reset"));
        assert_eq!(events, [Ok(message("a")), reset, Ok(message("b"))]);
    }

    /// The name, the data, the id and the line all count, however the stream is
    /// cut. What came before the long event is still read, nothing after it is.
    #[test]
    fn a_long_event_is_an_error() {
        const LIMIT: usize = 20;
        for long in [
            // One line that never ends, and one that does
            "data: 789012345678901",
            "data: 789012345678901\n\ndata: b\n\n",
            // A comment, held until its end too
            ": 3456789012345678901\n\ndata: b\n\n",
            // Short lines, each with the newline that is kept for it
            "data: 1234567\ndata: 9012345\n\ndata: b\n\n",
            &("data\n".repeat(18) + "\ndata: b\n\n"),
            // A name or an id, with the line after it
            "event: 1234567890\ndata: 56789\n\ndata: b\n\n",
            "id: 1234567890\ndata: 56789\n\ndata: b\n\n",
        ] {
            let wire = format!("data: a\n\n{long}");
            for size in 1..=wire.len() {
                let chunks = wire.as_bytes().chunks(size);
                let mut events = read_with(Parser::with_limit(LIMIT), chunks);
                // Each later chunk gives the error again
                events.dedup();
                assert_eq!(
                    events,
                    [Ok(message("a")), Err(TooLong { limit: LIMIT })],
                    "{long:?} in chunks of {size}"
                );
            }
        }
    }

    /// The limit is for one event, not for the stream, and can be met.
    #[test]
    fn an_event_at_the_limit_is_read() {
        let wire = "data: 7890\n\n: 34567890\n\n".repeat(5);
        let events = read_with(Parser::with_limit(10), [wire.as_bytes()]);
        assert_eq!(events, vec![Ok(message("7890")); 5]);
    }

    /// Invalid bytes grow threefold as they are replaced: that counts.
    #[test]
    fn replaced_bytes_count() {
        let wire = b"data:\xFF\xFF\xFF\xFF\n\n".as_slice();
        assert_eq!(
            read_with(Parser::with_limit(10), [wire]),
            [Err(TooLong { limit: 10 })]
        );
    }

    /// The stream ends with the error, without waiting for the server.
    #[test]
    fn a_long_event_ends_the_stream() {
        let first = Ok::<_, &str>("data: a\n\ndata: 78901");
        let bytes =
            futures::stream::iter([first]).chain(futures::stream::pending());
        let events = Parser::with_limit(10).events(bytes).collect();
        let error = TooLong { limit: 10 };
        assert_eq!(
            events.now_or_never(),
            Some(vec![Ok(message("a")), Err(error.into())])
        );
        assert_eq!(
            error.to_string(),
            "a server-sent event is longer than the limit of 10 bytes"
        );
    }
}
