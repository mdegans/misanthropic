---
name: misan-messages-api
description: >-
  Write Rust code against the `misanthropic` crate's non-streaming
  (`Client::message`) path — single messages, multi-turn chats, system
  prompts, structured output (`structured_output`, `add_examples`), and
  tool use (the `#[tool]` macro and manual `CustomMethodDef`s). Use
  when writing or editing Rust that calls the Anthropic Messages API through
  the `misanthropic` crate, or when the user mentions `misanthropic`,
  `Client::message`, or `Prompt`. For token-by-token streaming, see the
  misan-streaming-api skill instead.
---

# `misanthropic` — Non-Streaming (Message) API

> **Never read the API key from an environment variable**; read it from a
> file (or stdin) — environment variables leak to child processes and logs.

`misanthropic` is an unofficial, ergonomic, async Rust client for the
Anthropic Messages API. This skill covers the non-streaming `Client::message`
path. For streaming, see the **misan-streaming-api** skill.

- Crate: [`misanthropic`](https://crates.io/crates/misanthropic)
- Repository: <https://github.com/mdegans/misanthropic>
- Docs: <https://docs.rs/misanthropic>
- License: MIT

## Cargo.toml

```toml
[dependencies]
misanthropic = "1.0.0-alpha.2"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
# For the `#[tool]` macro (below). Already pulled in by the default `derive`
# feature, but tool *argument* structs need these directly:
schemars = "0.8"
serde = { version = "1", features = ["derive"] }
```

### Feature flags (selected)

Default features: `rustls-tls`, `langsan`, `client`, `batch`, `derive`,
`schema-order`, `schema-inline`, `schema-order-check`.

| Flag | Default | Purpose |
|------|---------|---------|
| `client` | yes | Enables `Client` (HTTP). Disable for wasm data-only. |
| `rustls-tls` | yes | Use rustls instead of system OpenSSL, with compiled-in Mozilla roots. |
| `langsan` | yes | Sanitizes text in requests **and** responses (allow-list of benign Unicode): from the first disallowed character to the last, all of it becomes `[N BYTES SANITIZED]`. `\r` is disallowed, so turn `\r\n` into `\n` first, or build without it. |
| `derive` | yes | The `#[tool]` / `#[derive(ToolArgs)]` macros. |
| `batch` | yes | Message Batches API. Does not build on wasm32. |
| `schema-order-check` | yes | Reject tool schemas with a required property after an optional one. |
| `prompt-caching` | no | Anthropic prompt-caching beta headers. |
| `markdown` | no | `ToMarkdown` trait, markdown rendering. |
| `image` / `png` / `jpeg` / `gif` / `webp` | no | Image support via the `image` crate. |

## Quick start — single message

```no_run
use misanthropic::{Client, Prompt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The key String is consumed and zeroized, and the stored key is
    // zeroed on drop. `Client::new` takes anything that is
    // `TryInto<Key>` (e.g. `String`). The `x-api-key` header is marked
    // sensitive on requests.
    // Read the key from a file (or stdin), never from an environment
    // variable. A key is exactly 108 bytes, so drop the trailing newline;
    // `truncate` keeps the one buffer, so all of it is zeroized.
    let mut key = std::fs::read_to_string("api.key")?;
    key.truncate(key.trim_end().len());
    let client = Client::new(key)?;

    // Build a Prompt (the request type) and send it. `Client::message`
    // forces `stream = false` and returns a `response::Message` directly.
    // `Prompt::user` (or `Prompt::from("…")`) is infallible — a lone turn
    // of text, image or document content is always legal. The appending
    // builders (`messages`, `add_message`, …) validate turn order and
    // return a `Result`, so they need a `?` — and not just for correctness:
    // an un-unwrapped `Result` would itself satisfy `impl Serialize` and
    // reach the wire as `{"Ok": {…}}` if the error type were serializable.
    // It deliberately isn't.
    let message = client.message(Prompt::user("What is 2+2?")).await?;

    // `response::Message` implements `Display` (prints content).
    println!("{message}");

    // Access fields:
    //   message.inner          — prompt::AssistantMessage (derefs to Content)
    //   message.inner.content  — Content (Display, iterable over Blocks)
    //   message.model          — model::Model
    //   message.stop_reason    — Option<StopReason>
    //   message.usage          — Usage; counters on usage.counts (TokenCounts),
    //                            read through via Deref (usage.input_tokens)

    Ok(())
}
```

## The `Prompt` builder

`Prompt` is the request type. It defaults to model **`Haiku45`** (Claude
Haiku 4.5) with `max_tokens = 4096`. All fields are public; the builder
methods are convenience helpers that return `Self`.

```rust
use misanthropic::{Id, Prompt, prompt::message::Role};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let prompt = Prompt::default()
    // Set model — accepts Id, model::Model, or any string.
    .model(Id::Sonnet46)
    // System prompt — accepts &str, String, or Content.
    .system("You are a helpful assistant.")
    // Append to the system prompt.
    .add_system("Respond concisely.")
    // Set max tokens.
    .max_tokens(1024)
    // Add a user message — returns Result because turn order is validated
    // (must alternate User/Assistant; first message must be User).
    .add_message((Role::User, "Hello!"))?;
# let _ = prompt;
# Ok(())
# }
```

### Available models (`Id` enum)

`.model(...)` takes an `Id`, a `model::Model`, or any string. The
`Id` enum tracks current and historical models (each variant
serializes to its wire ID, e.g. `Sonnet46` → `claude-sonnet-4-6`), with both
"latest"-style and pinned/dated variants. The **default** is `Haiku45`
(`claude-haiku-4-5`).

Rather than reproduce the list here (it drifts as models ship), see the
[`Id` docs](https://docs.rs/misanthropic/latest/misanthropic/model/enum.Id.html)
for the authoritative set — the variant↔wire-ID mapping is verified against the
live `/v1/models` endpoint by `test_client_models`. For a model not in the enum
yet, pass `model::Model::Custom("your-model-id".into())` or just the string.

### Messages — generic conversions

The crate leans **heavily on generics and `From`/`Into`** so call sites stay
clean. Every message method (`add_message`, `push_message`, `messages`,
`add_messages`, …) is bounded on `M: Into<Message>`, and the tuple
conversion is `(Role, T) where T: Into<Content>` — not just `&str`. A
`Message`/`Content`/`Block` can be built from a `&str`, a `String`, a
`tool::Use`, a `tool::Result`, an `Image`, a `DocumentSource`, a
`SearchResult`, an uploaded `files::File`, a slice of
`&str`, a `response::Message`, and more. So a tuple's second element is
whatever converts into `Content` — a string is just the common case.

```rust
use misanthropic::{Prompt, prompt::message::Role};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// messages replaces all messages; add_message appends one.
let prompt = Prompt::default().messages([
    (Role::User, "What is Rust?"),
    (Role::Assistant, "Rust is a systems programming language."),
    (Role::User, "What are its key features?"),
])?;
# let _ = prompt;
# Ok(())
# }
```

> **The crate is meant to be extended.** If something *logically* should
> convert and doesn't — e.g. `prompt.push_message(some_pushable_thing)` won't
> compile — that's usually a missing `From`/`Into` impl, not a design wall.
> Adding the conversion in the crate (it's a small, local change) is the
> idiomatic fix and a stated goal of the project; reach for that before
> contorting the call site.

### Role-pinned messages — `RoleMessage<R>`

All message types are one generic struct, `RoleMessage<R>`: a `role`, its
`content`, and two settings only a system message takes (`clear_at`,
`output_config`). Build one from a tuple or with `RoleMessage::new`:

- `Message` = `RoleMessage<Role>` — role known at runtime.
- `UserMessage` / `AssistantMessage` / `SystemMessage` =
  `RoleMessage<markers::{User, Assistant, System}>` — role pinned at compile
  time by a zero-sized marker that serializes as the role string, so the
  pin is **wire-invisible**.

Every `RoleMessage` derefs (and `DerefMut`s) to its `Content` — and `Content`
derefs to `Vec<Block>` — so content accessors and mutators (`len`, `iter`,
`push`, `cache`, …) apply directly. Mutation through the deref can never
change the role; that invariant lives in the type parameter.

```rust
use misanthropic::prompt::message::{
    AssistantMessage, Message, Role, SystemMessage, UserMessage, WrongRole,
};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// Role-pinned construction: From<&str>/String/Content, FromIterator<Block>.
let user = UserMessage::from("Hello!");
let reply = AssistantMessage::text("Hi — how can I help?");
let system: SystemMessage = "Prefer SI units.".into();

// Deref to Content (and through it to Vec<Block>) — no `.content()` dance.
assert_eq!(user.len(), 1);
let mut cached = reply.clone();
cached.cache(); // Content::cache via DerefMut — role untouchable.

// The marker is wire-invisible: pinned and erased serialize identically.
let erased = Message::from(user.clone());
assert_eq!(serde_json::to_string(&user)?, serde_json::to_string(&erased)?);

// Downcasting checks the role; `WrongRole` reports both sides.
let err: WrongRole =
    UserMessage::try_from(Message::from(reply)).unwrap_err();
assert_eq!(err.expected, Role::User);
assert_eq!(err.actual, Role::Assistant);
# let _ = (cached, system);
# Ok(())
# }
```

`Response::{message, into_message, unwrap_message}` return an
`AssistantMessage` (a response is an assistant turn by construction);
`prompt.push_message(reply)` accepts it directly. Deserializing a pinned type
rejects mismatched roles, so `serde_json::from_str::<UserMessage>(…)` doubles
as a role check. `SystemMessage` is the typed form of the mid-conversation
`Role::System` turn (Opus 4.8+; see turn-order notes below).

### Multi-turn conversation

```no_run
use misanthropic::{Id, Client, Prompt, prompt::message::Role};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;

let mut chat = Prompt::default()
    .model(Id::Sonnet46)
    .system("You are a helpful assistant.")
    .add_message((Role::User, "What is Rust?"))?;

let reply = client.message(&chat).await?;
println!("Assistant: {reply}");

// Append the assistant reply, then a user follow-up. `push_message` is the
// in-place version of `add_message` (both validate turn order).
chat.push_message(reply)?;
chat.push_message((Role::User, "What about memory safety?"))?;

let reply = client.message(&chat).await?;
println!("Assistant: {reply}");
# Ok(())
# }
```

### Prompt caching — `cache()` every turn

`cache()` marks the end of the prompt (5-minute TTL). Call it every turn: it
keeps Anthropic's 4-marker limit (the automatic slot counts) by sliding a
window — the new tail marker always stays, the oldest 5-minute message
markers go first, a 1-hour anchor only when no other 5-minute one is left,
and an evicted entry stays reachable while a kept marker is within ~20
blocks after it. `auto_cache()` lets the API place
the marker instead. Anthropic 400s a 1-hour marker after a 5-minute one
(`tools` → `system` → `messages`, automatic slot last), so the 1-hour and
automatic placements return a `CacheError` instead of building one;
`check_cache()` checks hand-placed markers the same way (the `Chat` driver
runs it before every request).

```rust
use misanthropic::{Prompt, prompt::{CacheError, message::Role}};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// 1-hour markers first: a long-lived prefix, then a 5-minute conversation.
let mut chat = Prompt::default()
    .system("<a long manual>")
    .cache_1h()?
    .add_message((Role::User, "Where do I start?"))?
    .cache();
assert!(chat.check_cache().is_ok());

// Each turn: push the reply and the next line, re-mark the end.
chat.push_message((Role::Assistant, "Chapter one."))?;
chat.push_message((Role::User, "And then?"))?;
chat = chat.cache();

// A 1-hour marker after those 5-minute ones would be a 400: refused.
let refused = chat.cache_1h();
assert!(matches!(refused, Err(CacheError::TtlOrder { .. })));
# Ok(())
# }
```

To have the cache warm before the first person asks, send
`client.message(prompt.prewarm()?)` at startup, and again within the cache's
TTL: it asks for no output (`max_tokens` 0), and `reply.is_prewarm()`. The
prompt is left as it was. A `PrewarmError` means that it has no marker, so
nothing would be cached, or that it can't be warmed as it stands (its last turn
waits for a tool result, or it continues a message thread).

### Long conversations — context editing and compaction

All beta: turn the flag on with `Client::beta`, for every request that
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

### Message threads — send only the new messages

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

### Seating turns — `Prompt::seat` (drivers)

`add_message` / `push_message` are the everyday appends. `Prompt::seat` is the
wire-legality *kernel* an agent loop wants: same-role tails **concatenate**
(portable to strict-alternation backends, and what Anthropic does server-side),
and mid-conversation `Role::System` notes seat the instant the tail permits —
otherwise **buffering** (never re-attributed to the user channel) until a later
seat opens a slot. The pending-system buffer is caller-owned, so it survives
across rounds; the crate owns the legality. `seat` reports what it did as
[`Seated`].

```rust
use misanthropic::{
    Prompt,
    prompt::{Seated, message::{Role, SystemMessage}},
};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let mut prompt = Prompt::default();
// The caller owns the buffer; code that never seats a system note passes
// `&mut vec![]` and just gets same-role merging.
let mut pending: Vec<SystemMessage> = vec![];

// Same-role tails concatenate rather than pushing an (illegal-on-some-backends)
// second turn.
prompt.seat((Role::User, "hi"), &mut pending)?;
prompt.seat((Role::Assistant, "one."), &mut pending)?;
assert_eq!(prompt.seat((Role::Assistant, "two."), &mut pending)?, Seated::Merged);

// An operator note can't follow this assistant tail, so it buffers...
assert_eq!(
    prompt.seat((Role::System, "Prefer minimal diffs."), &mut pending)?,
    Seated::Buffered,
);
assert!(!pending.is_empty());

// ...and rides the next user turn automatically. (After a system turn, the
// caller must pass the turn to the assistant next — system→user is illegal.)
prompt.seat((Role::User, "go on"), &mut pending)?;
assert!(pending.is_empty());
assert_eq!(prompt.messages.last().unwrap().role, Role::System);
# Ok(())
# }
```

[`Seated`]: https://docs.rs/misanthropic/latest/misanthropic/prompt/enum.Seated.html

### Conversation controls — effort, reminders, budgets, thinking (beta)

Each needs its `Beta` flag on the client (`Client::beta`), which is never added
for you:

```rust
use misanthropic::{
    Beta, Prompt,
    prompt::{
        ClearAt, Effort, PrefixMismatchBehavior, SystemMessage, Thinking,
        ThinkingDisplay, message::Role,
    },
};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let prompt = Prompt::user("Fix the failing test.")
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
`Prompt::tools` would (`Beta::InlineTools`). Not right after a paused turn:

```rust
use misanthropic::{Prompt, prompt::SystemMessage, tool::CustomMethodDef};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let prompt = Prompt::user("How many orders shipped yesterday?")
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

### Agent loops — `response.disposition()`

`response.disposition()` classifies a turn by what the loop must do next — the
pause / clip / dispatch lore in one exhaustive `match` (a new `Disposition`
breaks the build here, not silently in a driver). `response.tool_uses()`
iterates **every** client `tool::Use` in the turn (unlike `tool_use()`, which
returns only a trailing one) — but, like `tool_use()`, only on a `tool_use`
stop; the content's own `tool_uses()` (`response.inner.content`) is the raw
view, which a paused turn's calls and a turn inferred without a stop reason
need. Client calls run **only** from a `ToolUse` (or `Paused`) turn — a
`refusal` can cut a `tool_use` (or a server tool) short. The `chat`-feature
`Chat` driver runs this same match; see *The `Chat` driver* below for how it
hands a turn it can't use back.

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
        Disposition::Unknown => break,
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
            prompt.seat(response, &mut pending)?;
            if calls.is_empty() {
                continue;
            }
            let mut results = Vec::new();
            for call in calls {
                results.push(Block::from(toolbox.call(call).await));
            }
            prompt.seat((Role::User, results), &mut pending)?;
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
                prompt.seat(response, &mut pending)?;
            }
            break;
        }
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

### The `Chat` driver — hand-backs and resume

`Chat` (feature `chat`) runs the loop above over any `Transport`. A turn it
can't use is never seated and its calls never run: `run` returns a
`chat::Error { kind, prompt, pending, state, .. }` — `Stop::Clipped`
(`max_tokens`) or `Stop::Unusable` (a finished turn, e.g. a refusal, that
still calls tools or cuts a server tool short; dropped whole), or
`Stop::Compaction` (a summary, not a turn: swap it in yourself), or
`Stop::UnknownContent` (a tool turn with a block newer than this crate, which
may be one more call; with `Chat::deny_unknown()`, any turn) — alongside
transport, beat, tool and turn-order failures. It hands back everything a
resume needs: the prompt (legal to resend), buffered system notes, the state,
and the torn-down toolbox and configuration (hook, budget, caching, usage
sink). `error.resume(transport)` rebuilds the same `Chat` (re-preparing the
tools), which answers the prompt before asking for a beat — so resuming is a
loop. A finished run hands back the same `chat::Parts`; `Chat::from_parts`
carries on from them. Pass the beat closure as `&mut` to keep it across
resumes. `chat::Error` converts into a `BoxError` with `?`.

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

let mut chat = Chat::new(transport.clone(), Prompt::default(), ToolBox::new());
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

## Tool use — the `#[tool]` macro (preferred)

The `#[tool]` macro (default `derive` feature) turns an `impl` block into a
typed tool: it generates the wire definitions from your argument struct's
`JsonSchema`, and gives the type a concrete `impl Tool` so dispatch is typed
and validated — no hand-parsing of `serde_json::Value`.

```no_run
use misanthropic::{
    Client, Prompt,
    prompt::message::{Content, Role, UserMessage},
    tool::{Tool, tool},
};
use schemars::JsonSchema;
use serde::Deserialize;

// Argument struct. Field docs become the schema property descriptions the
// model sees (via `schemars`). Must be `Deserialize + JsonSchema`.
#[derive(Debug, Deserialize, JsonSchema)]
struct GetWeather {
    /// City name.
    city: String,
}

// A (possibly stateful) tool. Methods tagged `#[method]` must be
// `async fn(&mut self, args: ArgsTy) -> Result<Content, Content>`.
// `Ok` is the tool result; `Err` is a model-facing error.
struct Weather;

#[tool]
impl Weather {
    /// Get the weather for a city.
    #[method]
    async fn get_weather(
        &mut self,
        args: GetWeather,
    ) -> Result<Content, Content> {
        let report = format!("Sunny, 22C in {}", args.city); // your logic
        Ok(report.into())
    }
}

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;
let mut weather = Weather;

let mut chat = Prompt::default()
    .model(misanthropic::Id::Sonnet46)
    .system("Use tools when appropriate.")
    .add_message((Role::User, "What's the weather in Paris?"))?;

// Register the generated definition(s). Methods are namespaced by the tool
// type, e.g. `Weather__get_weather` (the `__` separator). `tools` /
// `add_tools` take anything `Into<MethodDef>`, so a tool's `definitions()`
// drops straight in (`register_tool(&weather)` is the same one-liner).
chat = chat.add_tools(weather.definitions());

let message = client.message(&chat).await?;

// `tool_uses()` yields every call in the turn (parallel calls too) and is
// empty unless stop_reason is ToolUse — never run calls from a Refusal /
// MaxTokens turn (they can be cut short).
let calls: Vec<_> = message.tool_uses().cloned().collect();
if !calls.is_empty() {
    chat.push_message(message)?;

    // Typed dispatch: `call.input` is deserialized into `GetWeather` and
    // validated. Bad arguments become a helpful, model-facing error
    // automatically. Returns a `tool::Result`.
    let mut results = Vec::new();
    for call in calls {
        results.push(weather.call(call).await);
    }
    // Every result goes back in ONE user turn.
    chat.push_message(results.into_iter().collect::<UserMessage>())?;

    let final_reply = client.message(&chat).await?;
    println!("{final_reply}");
}
# Ok(())
# }
```

Notes on the macro:

- Each `#[method]` becomes a real inherent method you can still call directly.
- Several calls in one turn? `message.tool_uses()` yields them all (empty
  unless `stop_reason` is `ToolUse`); answer them in **one** user turn, as
  above. `tool_use()` returns only the *last* call — complete only when
  parallel tool use is disabled.
- One `#[tool]` block can hold several `#[method]`s; each is namespaced
  `TypeName__method_name` (and a `ToolBox` adds its own segment:
  `toolbox__TypeName__method_name`).
- `#[tool(flat)]` puts method names on the wire **bare** — no `TypeName__`
  segment. Pair with `ToolBox::flat()` (no `toolbox__` segment either) for
  fully bare names, e.g. matching an MCP server's `create_post`. Collisions
  between two tools' bare names are debug-asserted at add time; note that
  un-flattening later renames the methods (prompt-cache / transcript churn).
- `#[method(defer_loading)]` marks a method's schema as deferrable for use
  with the tool-search server tool (large tool sets).
- `#[method(eager_input_streaming)]` streams a call's input as it is
  generated, unbuffered and unvalidated (only matters with `Client::stream`).
- **Declare required fields before optional ones** (`Option<…>` or
  `#[serde(default)]`). It's the one layout every engine generates in the
  same order (Anthropic keeps optionals in place; engines following the
  structured-outputs docs hoist required first), and field order changes what
  the model generates — put reasoning before answers. The default-on
  `schema-order-check` feature rejects interleaving in what you author: a
  compile error under `#[derive(ToolArgs)]`; under `#[tool]`, which can't
  see its args' fields, a panic from `ToolArgs::definition` (so `add_tool`)
  at runtime, plus a generated `#[cfg(test)]` test per method that fails
  your `cargo test` first; and an `Err` from `MethodBuilder::build` (escape
  hatch: `build_unchecked`). Received
  schemas (a deserialized `Prompt`) are only checked structurally.
- The `Tool` trait also has `definitions()`, `call()`, plus optional
  `on_init` / `on_turn` lifecycle hooks and `save_json` / `load_json` for
  state persistence.

See the runnable example: `misanthropic/examples/strawberry.rs`.

## Tool use — manual `CustomMethodDef` (no macro)

When you want a hand-written schema, build a `tool::CustomMethodDef` with
`CustomMethodDef::builder(...)` and hand it to `add_tool`. (This struct was
previously named `MethodDef`, and before that `Method`.)

> Don't reach for a `CustomMethodDef { .. }` struct literal: it's
> `#[non_exhaustive]`, so the API can grow fields (it already gained `strict`,
> `defer_loading`, `allowed_callers`) without breaking you — but only if you go
> through a constructor. Use `builder()` (fluent + validated),
> `CustomMethodDef::simple(name, desc)` for a trivial empty-schema tool, or
> the `#[tool]` macro above for new code. `try_add_tool` accepts a
> `MethodBuilder` directly, validating on add.

```no_run
use misanthropic::{
    Client, Prompt, json,
    prompt::{UserMessage, message::Role},
    tool::CustomMethodDef,
};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;

let mut chat = Prompt::default()
    .model(misanthropic::Id::Sonnet46)
    .add_tool(
        CustomMethodDef::builder("get_weather")
            .description("Get the weather for a city.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "city": { "type": "string", "description": "City name" }
                },
                "required": ["city"],
            }))
            // Optional, forward-compatible setters — call only what you need:
            //   .strict(true)              grammar-constrained decoding
            //   .defer_loading(true)       defer schema (tool-search)
            //   .eager_input_streaming(true)  stream input unbuffered
            //   .input_examples([…])?      sample inputs, any `Serialize`
            //   .programmatic()            allow code-execution callers
            //   .cache()                   prompt-caching breakpoint
            .build()?,
    )
    .system("Use tools when appropriate.")
    .add_message((Role::User, "What's the weather in Paris?"))?;

let message = client.message(&chat).await?;

// One result per call, all in ONE user turn (empty unless ToolUse).
let results: UserMessage = message
    .tool_uses()
    .map(|call| {
        // call.name  — tool name ("get_weather")
        // call.id    — unique ID for this call
        // call.input — serde_json::Value with arguments
        let city = call.input["city"].as_str().unwrap_or("?");
        let weather = format!("Sunny, 22C in {city}"); // your logic
        misanthropic::tool::Result::new(call.id.clone(), weather)
    })
    .collect();

if !results.is_empty() {
    chat.push_message(message)?;
    chat.push_message(results)?;

    let final_reply = client.message(&chat).await?;
    println!("{final_reply}");
}
# Ok(())
# }
```

Tool JSON someone else wrote (an MCP server, a saved `Prompt`) is *received*:
`CustomMethodDef::try_from(value)`, `from_serializable`, and deserializing a
`Prompt` check it structurally only, so it parses as written.
`CustomMethodDef::try_from_checked` holds it to the authoring bar instead —
with `schema-order-check`, required properties first — and returns a typed
`ToolBuildError` (`InvalidInputSchema` for a misorder, `Json` for a value
that isn't a tool definition):

```
use misanthropic::{
    json,
    tool::{CustomMethodDef, ToolBuildError},
};

let search = json!({
    "name": "search",
    "description": "Search the docs.",
    "input_schema": {
        "type": "object",
        "properties": {
            "query": { "type": "string" },
            "limit": { "type": "integer" },
            "lang": { "type": "string" }
        },
        "required": ["query", "lang"]
    }
});

let received = CustomMethodDef::try_from(search.clone()).unwrap();
assert_eq!(received.name, "search");
#[cfg(feature = "schema-order-check")]
assert!(matches!(
    CustomMethodDef::try_from_checked(search),
    Err(ToolBuildError::InvalidInputSchema { .. })
));
```

`add_tool` accepts anything `Into<MethodDef>` — a `CustomMethodDef`, a
`ServerMethodDef` (Anthropic-executed, e.g. `web_search`), or a `Memory` (the
client-executed memory tool). `try_add_tool` accepts `TryInto<CustomMethodDef>`
(e.g. a `MethodBuilder` with validation).

## Predefined tools — server tools & client-executed tools

Predefined tools are added by versioned name with no schema of your own. Most
are **server-executed**: Anthropic runs them and the result blocks arrive in
the response (you never call anything) — e.g. `web_search` (see
`examples/web_search.rs`), `web_fetch`, `code_execution`, the tool-search
tools.

The web tools' `default()` is the basic version, which every model takes.
`latest()` adds dynamic filtering: the model searches from code, so only what
the code prints costs tokens (Claude 4.6 and later; no beta header). Their
result blocks then carry a code-execution `caller`, and the code's own result
is a `CodeExecutionResultContent::Encrypted`; resend them as they came.

```
use misanthropic::{Prompt, tool::{AllowedCaller, ResponseInclusion, WebFetch, WebSearch}};

let prompt = Prompt::default()
    .add_tool(WebSearch::default().max_uses(3).allowed_domains(["docs.rs"]))
    .add_tool(WebFetch::default().max_uses(5).citations(true));

let filtered = Prompt::default()
    // Drop the raw results the code already consumed from the response.
    .add_tool(WebSearch::latest().response_inclusion(ResponseInclusion::Excluded))
    // The newest version without filtering: Haiku 4.5, or zero data retention.
    .add_tool(WebFetch::latest().allowed_callers([AllowedCaller::direct()]));
```

The **MCP connector** has the API call the tools of a remote MCP server (it is
not an MCP client: local servers don't work). It takes a server, one toolset
for it, and one `Beta::McpClient*` flag on the client:

```no_run
use misanthropic::{Beta, Client, Prompt, tool::{McpServer, McpToolset}};

# async fn f(key: String, token: String) -> Result<(), Box<dyn std::error::Error>> {
let client = Client::new(key)?.beta(Beta::McpClient20261121);
let prompt = Prompt::user("Is there a page on turn order?")
    .add_mcp_server(
        McpServer::new("wiki", "https://mcp.example.com/mcp")
            .authorization_token(token),
    )
    // or `.deny([…])`; with neither, every tool is enabled
    .add_tool(McpToolset::new("wiki").allow(["search", "read_page"]));
let response = client.message(&prompt).await?;
# Ok(())
# }
```

`Block::McpToolUse` and its `Block::McpToolResult` come in the same turn, like
a server tool's; `tool_uses()` leaves them out, and a paused turn is resumed
the same way. A `Block::McpToolListing` can come first, so don't assume the
first block is text, and send it back with the turn. A serialized `Prompt`
holds the token in the clear: `prompt.forget_mcp_tokens()` before saving one.

`code_execution` is the richest of these: enabling it gives the model a
sandboxed container with two sub-tools, whose outcomes come back as
`BashCodeExecutionToolResult` and `TextEditorCodeExecutionToolResult` blocks
(a *failed* bash command is still a `Result` with a non-zero `return_code`; the
`Error` variants are for the sub-tool itself failing):

```no_run
use misanthropic::{Prompt, prompt::message::{
    Block, BashCodeExecutionResultContent as Bash,
    TextEditorCodeExecutionResultContent as Edit, Role,
}, tool::ServerMethodDef};

# fn f(response: misanthropic::response::Message) -> Result<(), Box<dyn std::error::Error>> {
let _prompt = Prompt::default()
    .add_message((Role::User, "Sum 1..5 in a file with bash."))?
    .add_tool(ServerMethodDef::code_execution());

// Read the result blocks the container produced (in a response).
for block in response.inner.content.iter() {
    match block {
        Block::BashCodeExecutionToolResult { content, .. } => match content {
            Bash::Result { stdout, return_code, .. } => {
                println!("exit {return_code}: {stdout}");
            }
            Bash::Error { error_code, .. } => eprintln!("bash: {error_code}"),
            _ => {} // #[non_exhaustive]: new result shapes may appear
        },
        Block::TextEditorCodeExecutionToolResult { content, .. } => match content {
            Edit::Create { is_file_update, .. } => println!("created (update={is_file_update})"),
            Edit::View { content, .. } => println!("viewed: {content}"),
            Edit::StrReplace { lines, .. } => println!("edited: {} diff lines", lines.iter().flatten().count()),
            Edit::Error { error_code, .. } => eprintln!("editor: {error_code}"),
            _ => {}
        },
        _ => {}
    }
}
# Ok(())
# }
```

The **advisor** is a second, more capable model that yours can consult
mid-turn. It needs `Beta::AdvisorTool`, and a model at least as capable as the
prompt's. The advice is billed at the advisor's rates, and only counted in
`usage.iterations`:

```no_run
use misanthropic::{Beta, Client, Id, Prompt, prompt::message::Block, tool::Advisor};

# async fn f(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let client = client.beta(Beta::AdvisorTool);
let prompt = Prompt::default()
    .model(Id::Haiku45)
    .add_tool(Advisor::new(Id::Opus48).max_uses(2).max_tokens(2048));

let response = client.message(&prompt).await?;
for block in response.inner.content.iter() {
    if let Block::AdvisorToolResult { content, .. } = block {
        // `None` for an error, and for advice only the model can read (most
        // advisors newer than Opus 4.8). Send the block back either way.
        println!("advice: {:?}", content.text());
    }
}
# Ok(())
# }
```

A few are **client-executed**: Anthropic defines the schema, but the model
emits an ordinary `tool_use` that *you* run against storage you control, just
like a custom tool — so they *define* like a server tool and *execute* like a
custom one. Each has a focused guide; load the one you need:

- **memory** — persistent notes across sessions, filesystem-backed
  (`FsMemoryBackend`). See [MEMORY.md](MEMORY.md).
- **text editor** (`str_replace_based_edit_tool`) — view/edit files in a
  working tree (`FsEditorBackend`). See [TEXT_EDITOR.md](TEXT_EDITOR.md).
- **bash** — run shell commands in a torn-down-after sandbox, not a filesystem
  jail (`BashTool` over a `DockerSandbox`). See [BASH.md](BASH.md).
- **computer use** and **browser use** — a screen or a browser that you drive
  (`ComputerToolset`, `BrowserToolset`; no backend included). Their calls carry
  a `toolset_name` and run as ordered batches. See
  [COMPUTER_USE.md](COMPUTER_USE.md).

The first three share the same shape: `add_tool(Memory::latest())` /
`add_tool(TextEditor::latest())` (or wrap a sandbox in `BashTool`), then drive a
tool loop that executes each `tool_use` locally and feeds the `tool::Result`
back. Their backends drop into a `ToolBox` and route by their fixed bare name
with no special-casing.

Their configs take the same setters as the server tools (`version`, `strict`,
`allowed_callers`, `defer_loading`, `cache`), plus `input_examples` of their
typed `Command`, and `max_characters` on `TextEditor`. (Needs the features
`memory`, `text-editor` and `bash`.)

```rust
# #[cfg(all(feature = "memory", feature = "text-editor", feature = "bash"))]
# {
use misanthropic::{Prompt, tool::{Bash, Memory, TextEditor}};

let prompt = Prompt::default()
    .add_tool(Bash::latest())
    .add_tool(TextEditor::latest().max_characters(10_000))
    .add_tool(Memory::default().version("memory_20250818").cache());
# }
```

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

## Files — upload once, refer by id

`Client::upload_file` takes a `(name, data)` pair or a `files::Upload`
(`media_type`, `expires_in`, `from_path`) and returns a `files::File`. That
converts to a `Block` by its media type (document, image, or
`container_upload` for the code execution tool), to a `DocumentSource` or an
`Image`, and to the `FileId` the other endpoints take: `file`,
`download_file` (generated files only), `delete_file`. `files()` streams every
file. No beta flag is needed.

```rust,no_run
use misanthropic::{
    Client, Prompt,
    prompt::message::{Block, Role},
};

# async fn example(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let facts = client.upload_file(("facts.txt", "The sky is purple.")).await?;
let prompt = Prompt::default().add_message((
    Role::User,
    [
        Block::document_with_citations(&facts),
        "What color is the sky?".into(),
    ],
))?;
println!("{}", client.message(&prompt).await?);
client.delete_file(&facts).await?;
# Ok(())
# }
```

To cite your own retrieval results instead, send
`message::SearchResult::new(source, title, chunks).with_citations()`, in a user
message or as a tool's result.

## Agent Skills — upload one, then load it

A skill is a directory with a `SKILL.md` (YAML frontmatter with `name` and
`description`, then instructions). `Client::create_skill` takes
`skills::Files`: `from_dir`, `(path, data)` pairs, or a zip. The
`skills::SkillInfo` it returns goes straight into `Prompt::container`, beside
the `code_execution` tool. No beta flag is needed.

`from_dir` returns an error, naming the path, for a hidden file or directory
(`.env`, `.git`), a symbolic link, or more than 30 MB: anyone with a key to the
workspace can read an upload, so nothing goes up by accident or is left out in
silence. Add a hidden file the skill does need with `.file(path, data)`.

```rust,no_run
use misanthropic::{
    Client, Prompt, prompt::Skill, skills::Files, tool::ServerMethodDef,
};

# async fn example(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let skill = client.create_skill(Files::from_dir("brand-voice")?).await?;
let prompt = Prompt::user("Write our launch announcement.")
    .add_tool(ServerMethodDef::code_execution())
    .container(&skill); // its latest version, whatever that is by then
println!("{}", client.message(&prompt).await?);

// A new version is the whole directory again, not a delta. Pin one in
// production; anyone with a key to the workspace can upload another.
let files = Files::from_dir("brand-voice")?;
let version = client.create_skill_version(&skill, files).await?;
let prompt = prompt.container(Skill::custom(&skill).version(&version));

client.delete_skill(&skill).await?; // and every version of it
# Ok(())
# }
```

Also: `skills()` (every skill, Anthropic's too), `skills_from(source)`,
`skill`, `skill_versions`, `skill_version(&skill, "latest")`,
`download_skill_version` (a zip) and `delete_skill_version`. Anthropic's own
skills (`Skill::anthropic("xlsx")`) are pinned by date (`20251013`), not by the
version id the list gives.

## Structured output

`Prompt::structured_output::<T>()` constrains the response (grammar-based
decoding, not prompting) to a single text block of JSON matching `T`'s
schema, generated via `schemars` and sanitized to Anthropic's supported
subset (`additionalProperties: false` added, `oneOf` → `anyOf`, numeric/
string range keywords stripped — see `prompt::output::sanitize_for_anthropic`).
Parse with `response.json::<T>()`:

```no_run
use misanthropic::{Client, Id, Prompt, prompt::message::Role};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
struct Triage {
    /// Doc comments become schema descriptions — the model reads them.
    summary: String,
    severity: String,
    is_regression: bool,
}

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;

let prompt = Prompt::default()
    .model(Id::Haiku45)
    .structured_output::<Triage>()
    .add_message((Role::User, "Checkout shows $0.00 on mobile Safari."))?;

let triage: Triage = client.message(&prompt).await?.json()?;
# let _ = triage;
# Ok(())
# }
```

Notes:

- **Field order is generation order** — each field is context for the next,
  so put anchoring fields (a summary, say) first. The constrained decoder
  emits fields in schema `properties` order, and the default-on
  `schema-order` feature makes that your struct's declaration order.
  Measured, not assumed: the `live_generation_order` probe in
  `src/prompt/output.rs` reports it per model. Two caveats — a *tool* call
  without `strict` isn't grammar-constrained, so smaller models sometimes
  wander; and `#[serde(flatten)]`ed fields carry no ordering guarantee.
- **Few-shot**: `Prompt::add_examples([(input, output), …])` turns each
  `(impl Into<UserMessage>, T)` pair into a user/assistant exchange *and*
  seeds the schema from `T` — the constraint can't drift from the exemplars.
  Runnable example: `misanthropic/examples/few_shot_triage.rs`.
- **Lists**: the API requires a top-level *object* schema, so a list rides
  in `prompt::Items<T>` (`{"items": [T, …]}`). When streaming, pair it with
  `FilterExt::json_items::<T>()` to consume each element as it arrives —
  see the misan-streaming-api skill and
  `misanthropic/examples/triage_stream.rs`.
- The model can decline with `StopReason::Refusal`; changing the schema
  invalidates the prompt cache for the thread, so keep it stable when
  caching matters. `output_config` also carries `Effort` (token-spend
  control) — the granular builders (`structured_output`, `effort`) merge
  per-field rather than overwrite.

## Using `json!` instead of `Prompt`

> **For quick experiments and tests only.** In production, prefer `Prompt`:
> you get turn-order validation, the typed builder, model/feature helpers, and
> compile-time checking that raw JSON skips. Reach for `json!` to reproduce a
> payload quickly or in a throwaway test, not in real code.

`Client::message` accepts anything `Serialize`. You can use raw JSON:

```no_run
use misanthropic::{Client, json, prompt::message::Role};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;

let message = client
    .message(json!({
        "model": "claude-sonnet-4-6",
        "max_tokens": 1024,
        "system": "You are a pirate.",
        "messages": [{
            "role": Role::User,
            "content": "Ahoy!",
        }],
    }))
    .await?;

println!("{message}");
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

## Error handling

`Client` methods return `client::Result<T>` which wraps `client::Error`:

```no_run
use misanthropic::client::{Error, AnthropicError};

# async fn run(client: &misanthropic::Client, prompt: &misanthropic::Prompt) {
match client.message(prompt).await {
    Ok(msg) => println!("{msg}"),
    Err(Error::Anthropic(AnthropicError::RateLimit { message, .. })) => {
        eprintln!("Rate limited: {message}");
    }
    Err(Error::Anthropic(AnthropicError::Authentication { message, .. })) => {
        eprintln!("Auth error: {message}");
    }
    Err(e) => eprintln!("Error: {e}"),
}
# }
```

### Error variants

| Variant | Description |
|---------|-------------|
| `Error::HTTP` | Network / reqwest error |
| `Error::Credential` | No access token could be had (Workload Identity Federation): `credential::Error` says why, and `is_retryable()` whether to try again |
| `Error::TokenRefused` | The API refused (`401`) an access token that should still be good, and no new one could be had |
| `Error::InsecureUrl` / `Error::UrlLogin` | An access token is never sent over plain `http` (but to this machine), nor to a URL with a user name or password |
| `Error::Parse` | JSON deserialization failed |
| `Error::Anthropic(AnthropicError::*)` | API error (see below) |
| `Error::UnexpectedResponse` | Wrong response type (should not happen) |

**`AnthropicError` variants:** `InvalidRequest` (400), `Authentication`
(401), `Permission` (403), `NotFound` (404), `Conflict` (409),
`RequestTooLarge` (413),
`RateLimit` (429), `API` (500), `Overloaded` (529), `Timeout`, `Billing`,
`Unknown`. Every variant, as a `match` (the enum is `#[non_exhaustive]`, so
outside the crate it needs a `_` arm; the drift guard is a unit test,
`skill_docs::tests`, that fails until every variant is named here):

```rust
use misanthropic::client::AnthropicError;

# #[allow(unused_variables)]
# fn document(err: AnthropicError) {
match err {
    AnthropicError::InvalidRequest { .. } => {}    // 400
    AnthropicError::Authentication { .. } => {}    // 401
    AnthropicError::Permission { .. } => {}        // 403
    AnthropicError::NotFound { .. } => {}          // 404
    AnthropicError::Conflict { .. } => {}          // 409
    AnthropicError::RequestTooLarge { .. } => {}   // 413
    AnthropicError::RateLimit { .. } => {}         // 429
    AnthropicError::API { .. } => {}               // 500
    AnthropicError::Overloaded { .. } => {}        // 529
    AnthropicError::Timeout { .. } => {}
    AnthropicError::Billing { .. } => {}
    AnthropicError::Unknown { .. } => {}           // any other `kind`
    _ => {}                                        // #[non_exhaustive]
}
# }
```

Whatever the variant, `AnthropicError::request_id()` is the id to quote to
Anthropic's support, `AnthropicError::meta()` has the rate limits left as
`Message::meta()` does, and `AnthropicError::error_code()` names one cause of
the error: a typed `ErrorCode` (`ErrorCode::ThreadNotFound`,
`ErrorCode::MediaProcessingFailed`), or `ErrorCode::Other` by its id.
`AnthropicError::is_retryable()` says whether to send the request again. It goes
by `AnthropicError::should_retry()`, what the API itself says, if it does; then
by the code: a 429 is, but not one with `ErrorCode::EnforcedSpendLimitReached`,
which waiting won't lift; then by the status. To build an error by hand, use
`AnthropicError::new("not_found_error", "…")`.

`Error::retry_after()` is how long to wait first, from the `retry-after`
response header, as an `Option<std::time::Duration>`. Any failed response can
have one, whatever its status, and a gateway's answer that isn't the API's
JSON too:

```rust
use misanthropic::client::Error;

# fn handle(error: &Error) {
if error.is_retryable() {
    match error.retry_after() {
        Some(wait) => eprintln!("retry after {wait:?}"),
        None => eprintln!("retry, longer apart each time"),
    }
}
# }
```

## Message Batches — half price, within 24 hours

`Client::batch` submits any number of prompts at once, under generated ids
(`tagged_batch([("order_42", prompt), …])` to choose them: 1 to 64 letters,
digits, `-` or `_`, each once); `batch_poll` turns the `Pending` batch into a
`Ready` one with a result per prompt. The other methods take a batch by its
id or by anything that has one (`&Pending`, `&Ready`, `&Meta`, `&str`):

```rust,no_run
use futures::TryStreamExt;
use misanthropic::{Client, Prompt, batch::{Batch, BatchResult}};

# async fn example(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let mut pending = client.batch(["Hi!", "Hello?"].map(Prompt::user)).await?;

// client.batch_cancel(&pending).await?;    // keep polling: it still has to end

let ready = loop {
    // Sleep between polls, as your runtime does it. On `Err`, the
    // `batch::Error` hands `pending` back: don't drop it. Poll again if its
    // `client_error.is_retryable()`; any other error comes back every time.
    match client.batch_poll(pending).await? {
        Batch::Ready(ready) => break ready,
        Batch::Pending(still) => pending = still,
    }
};
for (_id, prompt, result) in &ready {
    match result {
        // Check `message.disposition()` as for any other response: a refusal
        // or a clipped reply is an `Ok` too, and so is one with a block newer
        // than this crate (`message.has_unknown()`).
        BatchResult::Ok(message) => {
            println!("{} -> {message}", prompt.messages[0]);
        }
        BatchResult::Error(error) => eprintln!("{error}"),
        // Not run, so not billed. Resubmit.
        BatchResult::Canceled | BatchResult::Expired => {}
        // A type newer than this crate, raw: save it, it was paid for.
        BatchResult::Unknown(value) => eprintln!("{value}"),
        other => eprintln!("{other:?}"),    // #[non_exhaustive]
    }
}
// Deleting is for good. `iter_missing` are the prompts whose result did not
// come through, `iter_unknown` those whose result wasn't understood.
if ready.iter_missing().next().is_none() && ready.iter_unknown().next().is_none() {
    client.batch_delete(&ready).await?;
}

// Every batch in the workspace, newest first, fetched page by page.
let mut batches = client.batches();
while let Some(meta) = batches.try_next().await? {
    println!("{}: {:?}", meta.id, meta.status);
}
# Ok(())
# }
```

If the process may restart meanwhile, save the batch's id and the tagged
prompts: `Pending::new(prompts, client.batch_meta(id).await?)` picks it up
again. `Client::batch_results(id)` gets the results without the prompts.

## Response structure

```text
response::Message
├── id: Cow<str>              — unique message ID
├── inner: AssistantMessage   — RoleMessage<markers::Assistant>, derefs to Content
│   ├── role: markers::Assistant
│   └── content: Content      — Display, iterable over Blocks
├── model: model::Model
├── stop_reason: Option<StopReason>
│   └── EndTurn | MaxTokens | StopSequence | ToolUse | PauseTurn | Compaction | Refusal | …
├── stop_sequence: Option<Cow<str>>
├── container: Option<Box<Container>>  — code execution; pass to Prompt::container
├── diagnostics: Option<Box<Diagnostics>> — see `cache_miss_reason()`
├── context_management: Option<Box<ContextManagement>> — what context edits cleared
├── input_transformations: Option<Vec<InputTransformation>> — thinking dropped (beta)
├── unknown_deltas: Vec<Delta>         — streamed, and newer than this crate
└── usage: Usage                       — NOT Copy (carries the strings below)
    ├── counts: TokenCounts            — Copy; flattened on the wire, Deref'd
    │   ├── input_tokens: u64          —   from Usage (so usage.input_tokens reads through)
    │   ├── output_tokens: u64
    │   ├── cache_creation_input_tokens: Option<u64>
    │   ├── cache_read_input_tokens: Option<u64>
    │   ├── cache_creation: Option<CacheCreation>
    │   ├── output_tokens_details: Option<OutputTokensDetails>
    │   └── server_tool_use: Option<ServerToolUsage>
    ├── service_tier: Option<Cow<str>>     — capacity tier that served the request
    ├── inference_geo: Option<Cow<str>>    — region that served the request
    ├── speed: Option<Speed>               — speed it ran at (Standard | Fast)
    └── iterations: Option<Vec<Iteration>> — per attempt or step; `billed()` sums them
```

A content block of a type newer than this crate is a `Block::Other`, never an
error. It holds the JSON as it came, goes back so when the turn is seated, and
is never run as a tool call. `message.has_unknown()` says whether there is
one, or anything else kept without being understood: a citation, a caller, a
server tool's result, a stop reason (`Content` and `Prompt` have it too, for
their blocks). Don't run the tools of such a turn: you may not see every call.
`message.deny_unknown()?` refuses the response, naming the type.

The numeric counters live on `usage.counts` (a [`TokenCounts`](crate::response::TokenCounts)), not directly
on `Usage`. Reads still work via `Usage`'s `Deref`, so `usage.input_tokens`
compiles — but for **accumulation**, hold a `TokenCounts`: it's `Copy` and
`Usage` isn't (the strings above keep it from being `Copy`). Copy `.counts` off
each response and `+=` into a running total — no `Usage` clones:

```rust
use misanthropic::response::{Usage, TokenCounts};

# #[allow(unused_variables)]
# fn document(usage: &Usage) {
let via_deref = usage.input_tokens;           // Deref<Target = TokenCounts>
let explicit = usage.counts.output_tokens;    // the same counters, named

// A running total is a `TokenCounts` (Copy + AddAssign), not a `Usage`:
let mut total = TokenCounts::default();
total += usage.counts;                         // AddAssign<TokenCounts>
# }
```

Four small request fields and where their answers land:

```rust
use misanthropic::{Prompt, prompt::{Diagnostics, Skill, Speed, Thinking}};

let prompt = Prompt::user("Hi!")
    // Fast mode, on the models that have it. Read back `usage.speed`.
    .speed(Speed::Fast)
    // Load an Agent Skill into the code execution container (needs the
    // `code_execution` tool). Later: `.container(container)` with the
    // response's, which carries its id and skills.
    .container(Skill::anthropic("xlsx"))
    // Ask why the prompt cache missed. `default()` on the first turn, then
    // `&response`; read `response.cache_miss_reason()`.
    .diagnostics(Diagnostics::default())
    // Sonnet 5.5's way to turn thinking off (others: `Thinking::Disabled`).
    .thinking(Thinking::BetweenTools);
```

`StopReason` in full, as a `match` (`#[non_exhaustive]`, so a `_` arm is
needed outside the crate; `skill_docs::tests` fails until a new variant is named
here, since the tree above is prose and can't be checked):

```rust
use misanthropic::response::StopReason;

# #[allow(unused_variables)]
# fn document(reason: StopReason) {
match reason {
    StopReason::EndTurn => {}       // natural stopping point
    StopReason::MaxTokens => {}     // hit max_tokens — never dispatch its calls
    StopReason::StopSequence => {}  // a stop sequence was generated
    StopReason::ToolUse => {}       // wants a tool call — see `tool_use()`
    StopReason::PauseTurn => {}     // server tool paused; resend to continue
    StopReason::Refusal => {}       // model declined (safety)
    // The context window ran out: cut off like MaxTokens; shorten the input.
    StopReason::ModelContextWindowExceeded => {}
    // The output never matched the output format's or a strict tool's
    // schema (models later than Claude 5.5): discard the whole response.
    StopReason::SchemaEnforcementFailed => {}
    // Stopped after a compaction summary (`Compact::pause`: resend to go
    // on; a `Compaction` request: the summary is the whole answer).
    StopReason::Compaction => {}
    // The server's time limit cut a resumable turn off: like MaxTokens.
    StopReason::ServerTimeout => {}
    // A reason newer than this crate, by its wire name: not a clean finish.
    StopReason::Other(name) => {}
    _ => {}                         // #[non_exhaustive]
}
# }
```

## Examples

Runnable examples live in `misanthropic/examples/` (run with
`cargo run --example <name> --all-features`). Read the one whose shape matches
your task — they're the most current, compiler-checked usage.

| Example | Covers |
|---------|--------|
| `strawberry.rs` | **Typed tool use** via the `#[tool]` macro (`count_letters`) — the canonical tool example. |
| `python.rs` | Tool use where the assistant calls a `python` tool to compute an answer. |
| `few_shot_triage.rs` | **Few-shot prompting** + structured output — triage a free-text bug report into a structured form. |
| `structured_commit_classifier.rs` | Structured output — classify a unified diff into a commit message. |
| `vote_intent.rs` | Structured output — analyze a social-network post into a typed result. |
| `message_threads.rs` | A **message thread**: each turn sends only its new messages. |
| `mid_conversation_system.rs` | Mid-conversation `Role::System` message (Opus 4.8+). |
| `interleaved_thinking.rs` | Adaptive extended thinking with interleaved thinking. |
| `tool_search.rs` | The tool-search server tool over a large, `defer_loading` tool set. |
| `web_search.rs` | The `web_search` server tool. |
| `mcp_connector.rs` | A remote MCP server's tools, called by the API. |
| `web_fetch.rs` | The `web_fetch` server tool, paired with `web_search`. |
| `advisor.rs` | The advisor tool — a small model consults a larger one mid-turn. |
| `code_execution.rs` | The `code_execution` server tool — bash + file editing in a sandbox container. |
| `programmatic_tool_calling.rs` | `code_execution` calling a `.programmatic()` custom tool from inside the container (PTC). |
| `memory.rs` | The client-executed `memory` tool (`FsMemoryBackend`) — see [MEMORY.md](MEMORY.md). |
| `text_editor.rs` | The client-executed `text_editor` tool (`FsEditorBackend`) — see [TEXT_EDITOR.md](TEXT_EDITOR.md). |
| `bash.rs` | The client-executed `bash` tool (`BashTool` over a `DockerSandbox`) — see [BASH.md](BASH.md). |
| `files.rs` | **The Files API** — upload a file, ask about it with citations, delete it. |
| `compaction.rs` | **Compaction on demand** — swap the history for the API's summary and carry on. |
| `skills.rs` | **The Skills API** — upload an Agent Skill, let the model use it, delete it. |
| `neologism.rs` | `Client::message` with a custom system prompt. |
| `website_wizard.rs` | **Streaming** (`Client::stream`) — see the misan-streaming-api skill. |

## Key design notes

- **API version** — the client asks for `2023-06-01`; a later release may
  default to a newer one. Pin it with `client.api_version(ApiVersion::…)`.
  `2026-10-21` removed `temperature` / `top_p` / `top_k`, and Claude 4.7 and
  later models reject non-default values on any version.
- **API keys** are zeroized on drop. The `x-api-key` header is marked sensitive.
  An access token (`sk-ant-oat01-…`) goes in `Client::bearer(token)` instead,
  which does not renew it.
- **No API key** — where an identity provider can vouch for the code
  (Kubernetes, GitHub Actions, a cloud), use Workload Identity Federation. The
  token is fetched at the first request, shared by clones and renewed in time:

  ```rust
  use misanthropic::{Client, Federation, federation::IdentityToken};

  let client = Client::from_credential(
      Federation::new(
          "fdrl_...",
          "00000000-0000-0000-0000-000000000000",
          // Read again for every exchange; `IdentityToken::from_fn` asks a
          // provider instead.
          IdentityToken::file("/var/run/secrets/anthropic.com/token"),
      )
      // Only if the rule covers more than one workspace.
      .workspace_id("wrkspc_..."),
  );
  ```

  A request whose token is refused (`401`) is sent once more with a new one,
  but not one that creates a batch, a file or a skill, or has MCP servers:
  repeat that yourself
  (`error.info().token_replaced` says that the next has a new token).

  Implement `credential::Source` for tokens from anywhere else. To swap the
  credential of a client, set `client.credential = key.into()`.
- **No `unsafe` code** — the crate uses `#[forbid(unsafe_code)]`.
- **Rate limits** are reported, not enforced: `message.meta()` (and
  `stream.meta()`) has the `request_id` to quote to support, and
  `rate_limits.{requests, input_tokens, output_tokens, …}`, each an
  `Option<RateLimit>` of `limit`, `remaining` and `reset`.
- **`Client` is cheap to clone** — it wraps `Arc`s internally.
- **Turn order is enforced (client-side)** — messages must alternate
  User/Assistant and the first must be User. Methods return `TurnOrderError`
  on violation. Exceptions: an assistant turn holding a `Block::Compaction`
  may come first, and be followed by another; Opus 4.8+ supports an
  authoritative mid-conversation `Role::System` turn (must follow a user turn
  and either end the array or precede an assistant turn); and **two adjacent
  assistant turns are allowed when the first contains a `ServerToolUse` or
  `McpToolUse` block** — the API pauses a long-running server tool with
  `StopReason::PauseTurn`, and you resume by appending the paused turn back.
  A server tool called *beside* a client one (`StopReason::ToolUse`) waits:
  send the `tool_result`s and nothing else, and the reply opens with the server
  tool's result. `Prompt::unfinished_server_tool_uses()` is non-empty until
  then, and `Chat` does it by itself. Note Anthropic itself **no longer
  enforces** strict alternation server-side, but many Anthropic-compatible
  backends still do, so the crate keeps the check (in `prompt.rs`,
  `check_turn_order` / `Message::may_precede`). Tool blocks are checked too:
  `tool_result`s must **lead** their user turn, and every client `tool_use`
  must be answered by a matching `tool_result` in the next turn — otherwise
  `TurnOrderError::ToolResultNotLeading` / `UnansweredToolUse`.
- **Seating kernel for drivers** — `Prompt::seat(msg, &mut Vec<SystemMessage>)`
  is the shared append used by agent loops: same-role tails merge, and
  `Role::System` content seats when the tail permits or buffers (never on the
  user channel) until it does, concatenating onto a system tail if it lands on
  one. Returns `Seated::{Appended, Merged, Buffered}`. See the seating example
  above. Pair it with `response.disposition()` (`Paused` / `Clipped` /
  `ToolUse` / `Done` / …) to decide what to seat — never a `Clipped` turn, and
  never run the calls of anything but a `ToolUse` / `Paused` one.
- **Owned data, no lifetimes** — public types own their string data
  (`Cow<'static, str>` under the hood, sanitized when `langsan` is on) and
  carry **no lifetime parameter**. You can freely store a `Use`/`Message`/etc.
  with no `.into_static()` dance — they are already `'static`. (The crate used
  to thread a pervasive `'a`; it was removed because it bought no real
  zero-copy — without `#[serde(borrow)]` every deserialized string allocates
  anyway — at a large ergonomic cost.)
