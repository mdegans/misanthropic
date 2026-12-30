# Long conversations, controls, fallbacks and resumption

Mostly beta: a feature's `Beta` flag goes on the client (`Client::beta`), and is
never added for you.

## Context editing and compaction

Turn the flag on for every request that
carries the edit or the block. Either let the API edit each request
(`context_management`), or ask for a summary and swap it in (`compaction`);
never both on one request.

```rust,no_run
use misanthropic::{
    Client, Prompt,
    beta::Beta,
    prompt::{ClearThinking, ClearToolUses, Compaction, context::Trigger},
    response::StopReason,
};

# async fn run(
#     client: Client,
#     mut chat: Prompt,
# ) -> Result<(), Box<dyn std::error::Error>> {
// Clear old tool results and thinking, server-side; `chat` keeps it all.
let editor = client.clone().beta(Beta::ContextManagement);
let request = chat
    .clone()
    .context_management(
        ClearToolUses::default()
            .trigger(Trigger::input_tokens(30_000))
            .keep(5),
    )
    // Needs `Prompt::thinking` on.
    .add_context_edit(ClearThinking::default().keep(2));
let reply = editor.message(&request).await?;
println!("{:?}", reply.context_management); // what was cleared

// Compact on demand: the answer is the summary, in place of the messages.
let compactor = client.beta(Beta::CompactOnDemand);
let ask = chat.clone().compaction(Compaction::summarize());
let summary = compactor.message(&ask).await?;
if let Some(StopReason::Compaction) = summary.stop_reason {
    chat.messages = vec![summary.into()];
}
# Ok(())
# }
```

To have the API compact at a threshold instead, within an ordinary request,
use the `prompt::Compact` edit with `Beta::CompactThreshold`: seat the turn as
usual, and keep sending the edit. `usage.billed()` includes what compactions
cost; `usage.input_tokens` does not.

## Message threads — send only the new messages

With the `Beta::MessageThreads` flag the API keeps the conversation for about
5 minutes. Keep the full `Prompt`; `on_thread` makes each request from it:
the messages since the last assistant turn when given the previous reply's
id, everything when given `None`. Push each reply before the next turn, and
replay on `thread_lost()`. `model`, `thinking`, `tool_choice`,
`output_config`, the automatic cache slot and the beta flags must not change
on a thread, and edits to `system`, `tools` or earlier messages aren't sent:
start over with `None` after one. Not for batches or `count_tokens`.

```rust
use misanthropic::{Beta, Client, Prompt, prompt::message::Role};

# async fn run(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let client = client.beta(Beta::MessageThreads);
let mut prompt = Prompt::default().system("Be brief.").auto_cache()?;
let mut thread = None;

for line in ["My word is plum.", "What is my word?"] {
    prompt.push_message((Role::User, line))?;
    let reply = match client.message(prompt.on_thread(thread)).await {
        // Expired (or never stored): send the whole conversation again.
        Err(e) if e.thread_lost() => {
            client.message(prompt.on_thread(None)).await?
        }
        reply => reply?,
    };
    thread = reply.thread(); // `None` after a refusal or a clipped turn.
    prompt.push_message(reply)?;
}
# Ok(())
# }
```

## Effort, reminders, budgets and thinking partway

```rust
use misanthropic::{
    Beta, Id, Prompt,
    prompt::{
        ClearAt, Effort, PrefixMismatchBehavior, SystemMessage, Thinking,
        ThinkingDisplay, message::Role,
    },
};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let prompt = Prompt::user("Fix the failing test.")
    .model(Id::Opus56)
    // Beta::TaskBudgets: what the model paces the whole loop to. Advisory.
    .task_budget(64_000)
    .thinking(
        Thinking::adaptive()
            // Beta::ThinkingDisplayUpdates (or `Titles`, when streaming, with
            // Beta::ThinkingDisplayTitles).
            .display(ThinkingDisplay::Updates)
            // Beta::ThinkingBindingControls: drop thinking whose history was
            // edited; `response.input_transformations` says which.
            .block_binding(PrefixMismatchBehavior::DropBlock),
    )
    // Beta::MidConversationSystemClearAt: seen for one turn, then free. Leave
    // it in the history as sent.
    .add_message(
        SystemMessage::from("Request independent reads together.")
            .clear_at(ClearAt::NextUserMessage),
    )?
    .add_message((Role::Assistant, "Fixed: the token had expired."))?
    // Beta::MidConversationOutputConfig: less effort from the next user turn,
    // keeping the cache that changing `Prompt::effort` would lose.
    .add_message(SystemMessage::effort(Effort::Low))?
    .add_message((Role::User, "Summarize that in a sentence."))?;
# let _ = (prompt, Beta::TaskBudgets);
# Ok(())
# }
```

Tools can change partway too, without losing the cache that editing
`Prompt::tools` would (`Beta::InlineTools`, on the models that take system
messages). Not right after a paused turn:

```rust
use misanthropic::{Id, Prompt, prompt::SystemMessage, tool::CustomMethodDef};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let prompt = Prompt::user("How many orders shipped yesterday?")
    .model(Id::Opus56)
    .add_tool(CustomMethodDef::simple("get_time", "Get the time."))
    .add_message(
        // Defined on the spot; a name offers a deferred or removed tool.
        SystemMessage::add_tool(CustomMethodDef::simple("count", "Count them."))
            .without_tool("get_time"),
    )?;
# let _ = prompt;
# Ok(())
# }
```

## Refusals: retry on another model, server-side

`Prompt::fallbacks` has the API retry a *refused* request on another model in
the same call (a rate limit or server error doesn't fall back). It needs
`Beta::ServerSideFallback`, on the conversation's later requests too:

```no_run
use misanthropic::{Beta, Client, Id, Prompt, prompt::Fallbacks};

# async fn run(client: Client) -> misanthropic::client::Result<()> {
let client = client.beta(Beta::ServerSideFallback);
let prompt = Prompt::user("How do I prevent buffer overflows in C?")
    .model(Id::Opus56)
    // Or name them: `.fallbacks([Id::Opus55, Id::Opus5])`, with settings
    // per model through `prompt::Fallback`.
    .fallbacks(Fallbacks::Default);

let reply = client.message(&prompt).await?;
if reply.used_fallback() {
    println!("answered by {}", reply.model.name());
}
# Ok(())
# }
```

- A `Block::Fallback` marks each handover. Send it back in place.
- `usage.iterations` has each attempt's tokens; the top-level counts are only
  the answering model's.
- If all decline, `stop_reason` is `StopReason::Refusal`, and
  `stop_details.category` is a `response::RefusalCategory`.
- In a stream the handover can come midway. `Prompt::seat` then drops what the
  API won't take back (`Content::drop_declined` does it by hand), and
  `tool_uses()` leaves out the calls of the model that declined.
- To retry a refusal yourself without paying to cache the prompt again, send
  its `stop_details.fallback_credit_token` with
  `Prompt::fallback_credit_token` on another model (`Beta::FallbackCredit`);
  `usage.fallback_credit` says whether it applied.

## Resuming a turn a limit cut off

With `Prompt::resumable` and `Beta::Resumption`, a turn that stops at
`max_tokens`, the server timeout or `pause_turn` can return a token to go on
from exactly there. `Prompt::resume` seats the paused blocks and the token,
and returns `false` once there is nothing to resume:

```no_run
use misanthropic::{Beta, Client, Id, Prompt};

# async fn run(
#     client: Client,
# ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
let client = client.beta(Beta::Resumption);
let mut prompt = Prompt::user("Write a long guide to SQL indexes.")
    .model(Id::Opus56)
    .resumable();

let mut reply = client.message(&prompt).await?;
for _ in 0..3 {
    if !prompt.resume(&reply)? {
        break;
    }
    reply = client.message(&prompt).await?;
}
# Ok(())
# }
```

`Chat` does this for a paused turn by itself; after a `Stop::Clipped`, call
`error.prompt.resume(&response)` and resume the run. A streamed response goes
through `with_message()` first: a resumed turn can't be applied to the prompt
event by event (`ApplyEventError::ResumedTurn`).

The block it stopped inside is in `reply.incomplete_content`, to show and
never to send back. A short response, a strict tool or an output format
usually gets no token.
