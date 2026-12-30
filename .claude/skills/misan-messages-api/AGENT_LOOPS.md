# Agent loops — `Chat`, or your own

Use the `Chat` driver unless you need a loop it can't be. The rest of this guide
is what it does, for those who write their own.

## The `Chat` driver — hand-backs and resume

`Chat` (feature `chat`) runs the model until it stops calling tools, answers
the calls from a `ToolBox`, then asks your closure for the next user turn
(`None` ends the run). It works over any `Transport`. A turn it
can't use is never seated and its calls never run: `run` returns a
`chat::Error { kind, prompt, pending, state, .. }`, whose `kind` is a `Stop`:

- `Clipped`: `max_tokens`, or the context window is full.
- `Unusable`: a finished turn, e.g. a refusal, that still calls tools or cuts a
  server tool short.
- `SchemaEnforcementFailed`: the output never matched its schema.
- `Compaction`: a summary, not a turn. Swap it in yourself.
- `UnknownContent`: a tool turn with a block newer than this crate, which may be
  one more call (with `Chat::deny_unknown()`, any turn that has one).
  `UnknownStopReason`: the same for a stop reason.
- `Prewarm` (`max_tokens` was 0), `NoResumptionToken` (a paused turn that can't
  go on), and the failures: `Transport`, `Beat`, `Tool`, `TurnOrder`, `Cache`.

It hands back everything a resume needs: the prompt (legal to resend), buffered
system notes, the state,
and the torn-down toolbox and configuration (hook, budget, caching, usage
sink). `error.resume(transport)` rebuilds the same `Chat` (re-preparing the
tools), which answers the prompt before asking for a beat — so resuming is a
loop. A finished run hands back the same `chat::Parts`; `Chat::from_parts`
carries on from them. Pass the beat closure as `&mut` to keep it across
resumes. The code execution container a turn ran in is kept for every later
turn, in `prompt.container`; `Chat::fresh_container()` starts the next user turn
in a new one. `chat::Error` converts into a `BoxError` with `?`.

```no_run
use misanthropic::{
    Prompt, Transport,
    chat::{BoxError, Chat, Stop},
    prompt::message::{Message, Role},
    tool::ToolBox,
};

# async fn converse<T: Transport + Clone>(
#     transport: T,
#     lines: Vec<&str>,
# ) -> Result<Prompt, BoxError> {
let mut lines = lines.into_iter();
let mut next_beat = async |_: &mut ()| {
    let line = lines.next();
    Ok::<_, BoxError>(line.map(|l| vec![Message::from((Role::User, l))]))
};

let mut chat = Chat::new(transport.clone(), Prompt::default(), ToolBox::new())
    // See each reply as it is seated.
    .on_assistant(|_state, reply| {
        println!("{}", reply.content);
        [reply.into()]
    });
loop {
    let mut error = match chat.run((), &mut next_beat).await {
        Ok((parts, ())) => return Ok(parts.prompt),
        Err(error) => error,
    };
    match &error.kind {
        // Nothing seated or run: raise the limit, resume.
        Stop::Clipped(_) => {
            let doubled = error.prompt.max_tokens.saturating_mul(2);
            error.prompt.max_tokens = doubled;
        }
        // A refusal (or other finished turn) that called tools: nothing ran.
        Stop::Unusable(response) => {
            return Err(format!("unusable: {:?}", response.stop_reason).into());
        }
        _ => return Err(error.into()),
    }
    (chat, _) = error.resume(transport.clone());
}
# }
```

It stops a beat after 8 rounds of tool calls: `max_consecutive_tool_calls` and
`on_budget_exhausted` change that. `Chat::cache` turns on prompt caching.

## Seating turns — `Prompt::seat_with`

`add_message` / `push_message` are the everyday appends. `Prompt::seat_with` is
the wire-legality *kernel* an agent loop wants: same-role tails **concatenate**
(portable to strict-alternation backends, and what Anthropic does server-side),
and mid-conversation `Role::System` notes seat the instant the tail permits —
otherwise **buffering** (never re-attributed to the user channel) until a later
seat opens a slot. The pending-system buffer is caller-owned, so it survives
across rounds; the crate owns the legality. `seat_with` reports what it did as
[`Seated`]. `Prompt::seat(message)` is the same without a buffer: a system note
that would have to wait is an error.

```rust
use misanthropic::{
    Prompt,
    prompt::{Seated, message::{Role, SystemMessage}},
};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let mut prompt = Prompt::default();
// The caller owns the buffer; code that never seats a system note uses
// `prompt.seat(message)` and just gets same-role merging.
let mut pending: Vec<SystemMessage> = vec![];

// Same-role tails concatenate rather than pushing an (illegal-on-some-backends)
// second turn.
prompt.seat_with((Role::User, "hi"), &mut pending)?;
prompt.seat_with((Role::Assistant, "one."), &mut pending)?;
assert_eq!(
    prompt.seat_with((Role::Assistant, "two."), &mut pending)?,
    Seated::Merged,
);

// An operator note can't follow this assistant tail, so it buffers...
assert_eq!(
    prompt.seat_with((Role::System, "Prefer minimal diffs."), &mut pending)?,
    Seated::Buffered,
);
assert!(!pending.is_empty());

// ...and rides the next user turn automatically. (After a system turn, the
// caller must pass the turn to the assistant next — system→user is illegal.)
prompt.seat_with((Role::User, "go on"), &mut pending)?;
assert!(pending.is_empty());
assert_eq!(prompt.messages.last().unwrap().role, Role::System);
# Ok(())
# }
```

[`Seated`]: https://docs.rs/misanthropic/latest/misanthropic/prompt/enum.Seated.html

## What to do with a turn — `response.disposition()`

`response.disposition()` classifies a turn by what the loop must do next — the
pause / clip / dispatch lore in one `match`. `Disposition` is
`#[non_exhaustive]`: name every case, and in the `_` arm hand back without
seating or dispatching, as for `Other`. `response.tool_uses()`
iterates **every** client `tool::Use` in the turn (unlike `tool_use()`, which
returns only a trailing one) — but, like `tool_use()`, only on a `tool_use`
stop; the content's own `tool_uses()` (`response.inner.content`) is the raw
view, which a paused turn's calls and a turn inferred without a stop reason
need. Client calls run **only** from a `ToolUse` (or `Paused`) turn — a
`refusal` can cut a `tool_use` (or a server tool) short.

```no_run
use misanthropic::{
    Client, Prompt,
    prompt::message::{Block, Message, Role, SystemMessage},
    response::Disposition,
    tool::{Tool, ToolBox},
};

# type Error = Box<dyn std::error::Error + Send + Sync>;
# async fn run(client: Client, mut toolbox: ToolBox) -> Result<(), Error> {
let mut prompt = Prompt::user("Run the tests and summarize the failures.");
toolbox.prepare(&mut prompt).await?;
let mut pending: Vec<SystemMessage> = vec![];

for _ in 0..8 { // round budget: a model that calls tools forever still stops
    let response = client.message(&prompt).await?;
    match response.disposition() {
        // max_tokens: tool calls may be missing arguments. NEVER seat or
        // dispatch; hand back — raise max_tokens (or ask for brevity), resend.
        Disposition::Clipped => break,
        // schema_enforcement_failed: the output never matched the output
        // format or a strict tool's schema. Discard it whole.
        Disposition::Discard => break,
        // StopReason::Other: a stop reason newer than this crate. Nothing
        // says the turn is whole, so hand back rather than guess.
        Disposition::Other => break,
        // A compaction summary (or a failed one), which only a prompt that
        // asks for compaction gets: not a turn, so never seat and resend it.
        Disposition::Compaction => break,
        // tool_use, or pause_turn (resending resumes the server tool): seat
        // it, answer any client calls in one tool_result-led user turn. Raw
        // calls: the gated `response.tool_uses()` misses a paused turn's.
        Disposition::Paused | Disposition::ToolUse => {
            let content = &response.inner.content;
            let calls: Vec<_> = content.tool_uses().cloned().collect();
            // tool_use without a call (a compaction on demand that called a
            // tool and wrote no summary): a resend would only try it again.
            if response.disposition().is_tool_use() && calls.is_empty() {
                break;
            }
            // The turn goes on in the container its code ran in: a
            // programmatic call's result is refused without the id.
            if let Some(ran_in) = &response.container {
                let container = prompt.container.get_or_insert_default();
                container.id = Some(ran_in.id.clone());
            }
            prompt.seat_with(response, &mut pending)?;
            if calls.is_empty() {
                continue;
            }
            let mut results = Vec::new();
            for call in calls {
                results.push(Block::from(toolbox.call(call).await));
            }
            prompt.seat_with((Role::User, results), &mut pending)?;
        }
        // end_turn / stop_sequence / refusal: seat and hand back — unless
        // it's empty (a 400) or cuts a call short (a refusal or a stop
        // sequence can leave a tool_use half-made, a refusal a server tool
        // too); drop such a turn whole (stripping could strand a server tool).
        Disposition::Done => {
            let turn = &response.inner;
            let usable = !turn.content.is_empty()
                && turn.content.tool_uses().next().is_none()
                && turn.unfinished_server_tool_uses().next().is_none();
            if usable {
                prompt.seat_with(response, &mut pending)?;
            }
            break;
        }
        // A disposition newer than this code: as for `Other`.
        _ => break,
    }
}
// A paused turn left in flight admits only its continuation: pop it (one
// message — continuations merge) before a user turn follows.
let in_flight =
    |turn: &Message| turn.unfinished_server_tool_uses().next().is_some();
if prompt.messages.last().is_some_and(in_flight) {
    prompt.messages.pop();
}
# Ok(())
# }
```

Clip handling is policy: hand back (above), then raise `max_tokens` and
resend, or nudge the model to be briefer. Continuing a partial assistant turn
(prefill) is backend-dependent — Anthropic rejects it with thinking enabled.

## Async tools — answer a slow call now, send its output later

On a model with `capabilities.async_tools`, answer a slow custom tool's call
with `tool::Result::running`, and send more results for the same id in later
user messages: `running` ones as it progresses, then one that ends it (`new`,
`completed` or `failed`). Declare `Wait` from the first request; the model
calls it when it has nothing to do until a result arrives, and you answer that
call like any other. **You own the loop**, the running calls and every timeout:
neither the API nor `Chat` tracks them. See [Anthropic's
guide](https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tools).

```
use misanthropic::{Prompt, prompt::message::{Block, Role}, tool::{self, Wait, WaitInput}};

# fn f(call: tool::Use, wait: tool::Use) -> Result<(), Box<dyn std::error::Error>> {
let prompt = Prompt::user("Run the tests.")
    .add_tool(Wait::default().max_wait_seconds(600))
    .add_message((Role::Assistant, call.clone()))?
    .add_message(tool::Result::running(call.id.clone(), "Started job 12."))?
    .add_message((Role::Assistant, wait.clone()))?;

// Hold the wait call until a result is ready, or for this long at most.
let _limit: Option<std::time::Duration> = WaitInput::try_from(&wait)?.timeout;

let prompt = prompt.add_message((Role::User, [
    Block::from(tool::Result::new(wait.id, "A result arrived.")),
    tool::Result::new(call.id, "Job 12: 228 passed.").into(),
]))?;
# Ok(())
# }
```

Turn order allows one result per call in a user message, none after the one
that ended the call, and results before any text; `add_message`, `seat` and
`check_turn_order` check it.

A tool that reports back by itself pushes through its `Mailbox`:
`mailbox.send(content, roles, completes)`. `completes` is the id of the call
whose work it reports, or `None` for a reminder. A `#[method]` gets that id
from an extra `#[call_id] id: Cow<'static, str>` parameter.
