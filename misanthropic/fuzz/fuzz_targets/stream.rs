//! No response body, however broken, panics on its way to an assembled message.
//! It may well be an error.
#![no_main]
use futures::{StreamExt, executor::block_on};
use libfuzzer_sys::fuzz_target;
use misanthropic::{
    sse,
    stream::{FilterExt, Stream},
};

fuzz_target!(|input: (u8, &[u8])| {
    let (size, wire) = input;
    let chunks: Vec<_> = wire
        .chunks(usize::from(size).max(1))
        .map(|chunk| Ok(chunk.to_vec()))
        .collect();
    let stream = Stream::new(sse::events(futures::stream::iter(chunks)));
    block_on(stream.with_message().for_each(|item| async move {
        // An error's text is made from what the server sent, too
        let _shown = match item {
            Ok(event) => format!("{event:?}"),
            Err(error) => format!("{error} {error:?}"),
        };
    }));
});
