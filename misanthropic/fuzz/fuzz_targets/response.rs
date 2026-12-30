//! A whole answer of the API, however broken: any of its types can be shown,
//! and is the same when it is saved and read again; and a message can go where
//! messages go.
#![no_main]
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::{
    Prompt, batch,
    client::AnthropicError,
    files,
    model::{ModelInfo, Models},
    prompt::message::{Block, Content},
    response, skills, stream,
};
use misanthropic_fuzz::{round_trip, saved, seat};
use serde_json::Value;

/// Everything there is to ask of a message.
fn ask(message: response::Message) {
    let _ = (
        message.meta(),
        message.tool_use(),
        message.tool_uses().count(),
        message.cache_miss_reason(),
        message.used_fallback(),
        message.resumption_token(),
        message.is_prewarm(),
        message.disposition(),
        message.thread(),
        message.usage.billed(),
        // Of a whole conversation, as a caller adds them up
        message.usage.clone() + message.usage.clone(),
        message.usage.input_tokens_reported(),
        message.json::<Value>().map_err(|e| e.to_string()),
        message.inner.content.thoughts().count(),
        message.inner.content.compaction_summary(),
        message.inner.content.after_fallback(),
        message.inner.content.mcp_tool_listings().count(),
        message.inner.content.iter().map(Block::len).max(),
        message.inner.unfinished_server_tool_uses().count(),
        message.inner.ends_in_server_tool_result(),
    );
    if let Some(done) = &message.context_management {
        done.applied_edits.iter().for_each(|edit| {
            edit.cleared_input_tokens();
        });
    }
    assert_eq!(
        message.has_unknown(),
        message.clone().deny_unknown().is_err(),
        "the two disagree"
    );
    if let Some(whole) = message.clone().remove_incomplete_thought() {
        saved(&whole);
    }

    let mut content = message.inner.content.clone();
    content.drop_declined();
    let left = saved(&content);
    assert_eq!(content.drop_declined(), [], "all goes the first time");
    assert_eq!(content, left);

    let mut prompt = Prompt::user("Hi!");
    let _refused = prompt.resume(&message);
    let mut prompt = Prompt::user("Hi!");
    seat(&mut prompt, message.clone());
    prompt.unfinished_server_tool_uses();
    // Continued, and answered
    seat(&mut prompt, message);
    seat(
        &mut prompt,
        (misanthropic::prompt::message::Role::User, "Go on"),
    );
}

fuzz_target!(|json: &str| {
    if let Some(message) = round_trip::<response::Message>(json) {
        ask(message);
    }
    if let Some(error) = round_trip::<AnthropicError>(json) {
        let _ = (
            error.to_string(),
            error.kind(),
            error.status(),
            error.retry_after(),
            error.is_retryable(),
            error.thread_lost(),
        );
    }
    if let Some(result) = round_trip::<batch::BatchResult>(json) {
        let _result: Result<response::Message, _> = result.into();
    }
    if let Some(page) = round_trip::<Models>(json) {
        let _ = (page.next(), page.previous());
    }
    round_trip::<ModelInfo>(json);
    round_trip::<Content>(json);
    round_trip::<batch::Batches>(json);
    round_trip::<batch::Meta>(json);
    round_trip::<batch::Deleted>(json);
    round_trip::<files::File>(json);
    round_trip::<skills::SkillInfo>(json);
    round_trip::<skills::SkillVersion>(json);
    round_trip::<response::TokenCount>(json);
    round_trip::<stream::Event>(json);
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 0)
});
