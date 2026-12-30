//! What an OpenAI-compatible server sends, whole or in chunks, one a line:
//! the assembled message is the same however the chunks are grouped, and goes
//! back to the server as it came.
#![no_main]
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::{
    Prompt,
    openai::{
        ChatCompletionChunk, ChatCompletionRequest, ChatCompletionResponse,
        ChatContent, ChatMessage, ChatStreamAccumulator,
    },
    prompt::Message,
};
use misanthropic_fuzz::{round_trip, saved, seat};

fn assemble(
    chunks: impl IntoIterator<Item = ChatCompletionChunk>,
) -> (Option<Message>, Option<String>) {
    let mut all = ChatStreamAccumulator::new();
    chunks
        .into_iter()
        .for_each(|chunk| all.process_chunk(chunk));
    let reason = all.finish_reason().map(String::from);
    (all.into_message(), reason)
}

/// The assistant's message, as it goes back.
fn sent_back(message: &Message) -> ChatMessage {
    let mut prompt = Prompt::user("Hi!");
    prompt.messages.push(message.clone());
    seat(&mut Prompt::user("Hi!"), message.clone());
    let mut messages = ChatCompletionRequest::from(&prompt).messages;
    messages.pop().expect("the message")
}

fuzz_target!(|text: &str| {
    let chunks: Vec<ChatCompletionChunk> = text
        .lines()
        .filter_map(|line| {
            round_trip(line.strip_prefix("data:").unwrap_or(line).trim())
        })
        .collect();
    let (message, reason) = assemble(chunks.clone());

    // All the choices in one chunk
    let mut choices = chunks.clone().into_iter().flat_map(|c| c.choices);
    let one = chunks.first().cloned().map(|first| ChatCompletionChunk {
        choices: choices.by_ref().collect(),
        ..first
    });
    assert_eq!((message.clone(), reason), assemble(one));

    if let Some(message) = message {
        saved(&message);
        let back = sent_back(&message);
        let said: String = chunks
            .iter()
            .flat_map(|chunk| &chunk.choices)
            .filter_map(|choice| choice.delta.content.as_deref())
            .collect();
        let back = match back.content {
            Some(ChatContent::Text(text)) => text,
            None => String::new(),
            other => panic!("text became {other:?}"),
        };
        assert_eq!(said, back);
    }

    if let Some(response) = round_trip::<ChatCompletionResponse>(text) {
        response.finish_reason();
        if let Some(message) = response.into_message() {
            saved(&message);
            sent_back(&message);
        }
    }
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 0)
});
