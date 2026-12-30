//! `sse::Parser` never panics, reads a stream the same however it is cut, and
//! agrees with the `sse-core` crate. With a limit it reads the same, up to an
//! event that is too long.
#![no_main]
use libfuzzer_sys::fuzz_target;
use misanthropic::sse::Parser;
use sse_core::{SseDecoder, SseEvent};

/// Name, data and id.
type Event = (String, String, String);

fn read<'a>(chunks: impl Iterator<Item = &'a [u8]>) -> Vec<Event> {
    let mut parser = Parser::default();
    chunks
        .flat_map(|chunk| parser.push(chunk))
        .map(|event| event.expect("below its size limit"))
        .map(|event| (event.event, event.data, event.id.to_string()))
        .collect()
}

/// The events up to one longer than `limit`, and whether there was one.
fn limited<'a>(
    limit: usize,
    chunks: impl Iterator<Item = &'a [u8]>,
) -> (Vec<Event>, bool) {
    let mut parser = Parser::with_limit(limit);
    let mut events = Vec::new();
    let mut failed = false;
    for event in chunks.flat_map(|chunk| parser.push(chunk)) {
        match event {
            Ok(event) => {
                assert!(!failed, "an event after the error: {event:?}");
                let size = event.data.len() + event.id.len();
                assert!(size <= limit, "{size} bytes, for {limit}");
                events.push((event.event, event.data, event.id.to_string()));
            }
            Err(error) => {
                assert_eq!(error.limit, limit);
                failed = true;
            }
        }
    }
    (events, failed)
}

fn reference(mut wire: &[u8]) -> Vec<Event> {
    let mut decoder = SseDecoder::new();
    std::iter::from_fn(|| decoder.next(&mut wire))
        .filter_map(|event| match event.expect("below its size limit") {
            SseEvent::Message(message) => Some((
                message.event.into_owned(),
                message.data,
                message.last_event_id.as_deref().unwrap_or_default().into(),
            )),
            SseEvent::Retry(_) => None,
        })
        .collect()
}

fuzz_target!(|input: (u8, &[u8])| {
    let (size, wire) = input;
    let whole = read(std::iter::once(wire));
    assert_eq!(whole, read(wire.chunks(usize::from(size).max(1))));
    assert_eq!(whole, read(wire.chunks(1)));
    assert_eq!(whole, reference(wire));

    let limit = usize::from(size);
    let (events, failed) = limited(limit, std::iter::once(wire));
    assert!(whole.starts_with(&events), "{whole:?} became {events:?}");
    assert!(failed || events == whole, "events lost without an error");
    for size in [1, 7] {
        let cut = limited(limit, wire.chunks(size));
        assert_eq!((&events, failed), (&cut.0, cut.1), "cut by {size}");
    }
});
