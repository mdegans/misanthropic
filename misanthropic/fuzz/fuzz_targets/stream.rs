//! No response body, however broken, panics on its way to an assembled message.
//! It may well be an error; one over the size limit is the last thing in it.
#![no_main]
use futures::{StreamExt, executor::block_on};
use libfuzzer_sys::fuzz_target;
use misanthropic::{
    sse,
    stream::{Error, FilterExt, Stream},
};

fuzz_target!(|input: (u8, &[u8])| {
    let (size, wire) = input;
    let chunks: Vec<_> = wire
        .chunks(usize::from(size).max(1))
        .map(|chunk| Ok(chunk.to_vec()))
        .collect();
    // Small enough to be met, for some
    let parser = sse::Parser::with_limit(64 * usize::from(size));
    let events = parser.events(futures::stream::iter(chunks));
    let items = Stream::new(events).with_json().with_message();
    let items: Vec<_> = block_on(items.collect());
    for (at, item) in items.iter().enumerate() {
        // An error's text is made from what the server sent, too
        let _shown = match item {
            Ok(event) => format!("{event:?}"),
            Err(error) => format!("{error} {error:?}"),
        };
        if let Err(Error::TooLong { .. }) = item {
            assert_eq!(at + 1, items.len(), "something after the end");
        }
    }
});
