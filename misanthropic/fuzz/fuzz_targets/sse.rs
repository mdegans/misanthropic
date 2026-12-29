//! `sse::Parser` never panics, reads a stream the same however it is cut, and
//! agrees with the `sse-core` crate.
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
        .map(|event| (event.event, event.data, event.id.to_string()))
        .collect()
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
});
