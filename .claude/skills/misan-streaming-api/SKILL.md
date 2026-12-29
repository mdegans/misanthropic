---
name: misan-streaming-api
description: >-
  Write Rust code against the `misanthropic` crate's streaming
  (`Client::stream`) path — SSE event streams, the `FilterExt` combinators
  (`text`, `deltas`, `with_message`, `with_tool_use`), incremental token
  output, and streaming tool-call assembly. Use when writing or editing Rust
  that streams from the Anthropic Messages API via `misanthropic`, or when the
  user mentions `Client::stream`, `FilterExt`, streaming deltas, or
  token-by-token output. For single-shot requests, see the misan-messages-api
  skill instead.
---

# `misanthropic` — Streaming API

> **Never read the API key from an environment variable**; read it from a
> file (or stdin) — environment variables leak to child processes and logs.

`misanthropic` is an unofficial, ergonomic, async Rust client for the
Anthropic Messages API. This skill covers the streaming `Client::stream`
path. For single-message (non-streaming) usage, see the **misan-messages-api**
skill.

- Crate: [`misanthropic`](https://crates.io/crates/misanthropic)
- Repository: <https://github.com/mdegans/misanthropic>
- Docs: <https://docs.rs/misanthropic>
- License: MIT

## Cargo.toml

```toml
[dependencies]
misanthropic = "1.0.0-alpha.2"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
futures = "0.3"  # needed for TryStreamExt, StreamExt
```

## Quick start — streaming text

```no_run
use futures::TryStreamExt;
use misanthropic::{
    Id, Client, Prompt,
    prompt::message::Role,
    stream::FilterExt,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Read the key from a file, never from an environment variable.
    let mut key = std::fs::read_to_string("api.key")?;
    key.truncate(key.trim_end().len()); // drop the trailing newline
    let client = Client::new(key)?;

    // `Client::stream` forces `stream = true` and returns a `Stream`
    // (implements `futures::Stream<Item = Result<Event, Error>>`).
    let stream = client
        .stream(
            Prompt::default()
                .model(Id::Sonnet46)
                .system("You are a helpful assistant.")
                .add_message((Role::User, "Write a haiku about Rust."))?,
        )
        .await?
        // Extract only text deltas as owned `String`s.
        .text();

    // Collect the entire response.
    let response: String = stream.try_collect().await?;
    println!("{response}");

    Ok(())
}
```

> **Note:** there is no `filter_rate_limit` combinator. Rate limiting is
> applied *before* the request is sent (a token bucket inside the `Client`),
> so the stream you receive does not normally carry transient
> `RateLimit`/`Overloaded` events to filter out. Handle any error item the
> stream yields like any other `Result::Err`.

## Print tokens as they arrive

```no_run
use futures::TryStreamExt;
use misanthropic::{Id, Client, Prompt, prompt::message::Role, stream::FilterExt};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;

let stream = client
    .stream(
        Prompt::default()
            .model(Id::Sonnet46)
            .add_message((Role::User, "Tell me a joke."))?,
    )
    .await?
    .text();

// Use `map_ok` to print each piece as it arrives, then collect.
let full: String = stream
    .map_ok(|piece| {
        print!("{piece}");
        piece
    })
    .try_collect()
    .await?;
println!(); // final newline
# Ok(())
# }
```

## Using `json!` for the request

`Client::stream` accepts anything `Serialize`:

```no_run
use futures::TryStreamExt;
use misanthropic::{Client, json, prompt::message::Role, stream::FilterExt};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;

let stream = client
    .stream(json!({
        "model": "claude-sonnet-4-6",
        "max_tokens": 4096,
        "system": "You are a website generator.",
        "messages": [{
            "role": Role::User,
            "content": "Build me a landing page for a coffee shop.",
        }],
    }))
    .await?
    .text();

let html: String = stream.try_collect().await?;
std::fs::write("output.html", &html)?;
# Ok(())
# }
```

## Stream events and `FilterExt`

The raw `Stream` yields `Result<Event, stream::Error>`. The `FilterExt` trait
(import from `misanthropic::stream::FilterExt`) provides ergonomic combinators.
It is auto-implemented for any `Stream<Item = Result<Event, Error>> + Send`, so
the methods compose by chaining.

| Method | Returns | Description |
|--------|---------|-------------|
| `.deltas()` | `Stream<Result<Delta, Error>>` | Only `ContentBlockDelta` events, as `Delta` values. |
| `.text()` | `Stream<Result<String, Error>>` | Only text deltas, as owned `String`s (built on `.deltas()`). |
| `.with_message()` | `Stream<Result<Event, Error>>` | Assembles a complete `response::Message` and yields it as `Event::Message` at stream end (implies `with_tool_use`). |
| `.with_message_ip(&mut Option<Message>)` | `Stream<Result<Event, Error>>` | Same, but assembles *in place* so you can break early and keep the partial message. |
| `.with_tool_use()` | `Stream<Result<Event, Error>>` | Assembles complete `tool::Use` from JSON deltas and yields it as `Event::ToolUse` (skips raw `input_json_delta` events, and the call's `ContentBlockStop`). Fires *before* the stop reason — display only; dispatch from `Event::Message` (below). |
| `.with_json()` | `Stream<Result<Event, Error>>` | Incrementally scans text / tool-input JSON and yields each completed element of the outermost array as `Event::JsonObject`, as its bytes arrive. Apply *upstream* of `with_tool_use` / `with_message`. |
| `.deny_unknown()` | `Stream<Result<Event, Error>>` | Ends the stream with `Error::Unknown` at the first thing this crate would keep without understanding. Put it *before* `with_message`. |
| `.json_items::<T>()` | `Stream<Result<T, Error>>` | Typed `with_json`: each element deserialized to `T`. Pair with `structured_output::<Items<T>>()`. |

### Chaining

```rust
# use misanthropic::stream::FilterExt;
# fn f(stream: impl misanthropic::stream::FilterExt) {
// Only text pieces:
let text_stream = stream.text();
# }
```

```rust
# use misanthropic::stream::FilterExt;
# fn f(stream: impl misanthropic::stream::FilterExt) {
// Assembled tool-use events (for display — see "Streaming with tool use"):
let events = stream.with_tool_use();
# }
```

Errors pass through every combinator. A stream that ends before `message_stop`
ends with `Error::Unfinished`, so collecting `.text()` never passes half an
answer for a whole one.

### Types newer than the crate

Anthropic may add event, delta and block types at any time, so an unknown one
is an ordinary item, never an error: `Event::Other`, `Delta::Other`, or a
`ContentBlockStart` with a `Block::Other`, each holding the JSON as it came.
`with_message()` keeps what it can't place, and `message.has_unknown()` says
so. But an unknown delta for a tool call is an `Err` item, and the call is not
in the message: its input can't be known. The same goes for a call with a frame
that doesn't parse (`Error::Parse`) in the middle of its input. An unknown block that was streamed
in pieces is its opening plus the raw deltas (`UnknownBlock::is_unassembled`):
it can be saved, but a `Prompt` refuses it (`TurnOrderError::Unassembled`).
`.text()` leaves out the text of an unknown block.

To refuse them instead, say so where you read the stream:

```rust
# use misanthropic::stream::FilterExt;
# fn f(stream: impl misanthropic::stream::FilterExt) {
let events = stream.deny_unknown().with_message();
# }
```

## Recording the raw wire (`Stream::record`)

`Stream::record(impl futures::io::AsyncWrite)` tees every raw `data:` payload
into the writer as one wrapped `{"Ok": …}`/`{"Err": …}` jsonl line — the
`*.sse.stream.jsonl` fixture format (`misanthropic/test/data/README.md`),
written as raw bytes, never re-serialized through the crate's types. Each line
is written and flushed *before* its event is yielded, so a recording survives
the process dying mid-stream; the writer is closed at stream end, and a write
error stops the recording without poisoning the stream. Chain it *before* the
`FilterExt` combinators (it is a method on the concrete `Stream` the client
returns):

```rust,no_run
# use misanthropic::{Client, Prompt, stream::FilterExt};
# async fn f(client: Client, prompt: Prompt, file: impl futures::io::AsyncWrite + Send + 'static) -> Result<(), Box<dyn std::error::Error>> {
let mut text = client.stream(&prompt).await?.record(file).text();
# Ok(()) }
```

(A tokio `File` adapts via `tokio_util::compat::TokioAsyncWriteCompatExt` —
the crate itself stays runtime-agnostic.)

`Stream::replay(&str)` is the inverse: it feeds a recording (or a checked-in
fixture) back through the real parse path, exactly as the live wire would
arrive — record a session in production, replay it offline in tests:

```rust
# use misanthropic::stream::{FilterExt, Stream};
let events = Stream::replay(include_str!(
    "../../../misanthropic/test/data/text.sse.stream.jsonl"
))
.with_message();
```

## Raw event types (`stream::Event`)

Every `Event` variant, shown as a `match`. `Event` is `#[non_exhaustive]`, so
outside the crate a `_` arm is required; the **drift guard** is the unit test
`skill_docs::tests`, which fails when an `Event` variant (a new server event, say)
isn't named in this list.

```rust
use misanthropic::stream::Event;

# #[allow(unused_variables)]
# fn document(event: Event) {
match event {
    Event::Ping => {}                                  // periodic keep-alive
    Event::MessageStart { message } => {}              // response::Message, empty content
    Event::ContentBlockStart { index, content_block } => {}
    Event::ContentBlockDelta { index, delta, .. } => {}    // delta: stream::Delta
    Event::ContentBlockStop { index, .. } => {}
    Event::MessageDelta { delta, usage, .. } => {}         // usage: Option<Usage>
    Event::MessageStop => {}
    // Synthetic — assembled by FilterExt, never sent by the API:
    Event::Message { message } => {}                   // via with_message()
    Event::ToolUse { tool_use } => {}                  // via with_tool_use(); display only
    Event::ServerToolUse { tool_use } => {}            // via with_tool_use(); server tool (e.g. web_search)
    Event::McpToolUse { tool_use, server_name, .. } => {}  // via with_tool_use(); a remote MCP server's tool, run by the API
    Event::JsonObject { index, value } => {}           // via with_json(); element of the outermost array
    Event::Other(unknown) => {}                        // a type newer than the crate: unknown.kind()
    _ => {}                                            // #[non_exhaustive]
}
# }
```

## Delta types (`stream::Delta`)

A `match` over every `Delta` kind (`#[non_exhaustive]`, hence the `_` arm) —
also drift-guarded by `skill_docs::tests`, so a new delta kind (Anthropic adds
these over time) fails the tests until it is documented here.

```rust
use misanthropic::stream::Delta;

# #[allow(unused_variables)]
# fn document(delta: Delta) {
match delta {
    Delta::Text { text } => {}                    // text content
    Delta::Json { partial_json } => {}            // tool input JSON fragment
    // Extended thinking (Sonnet 3.7+). With `Beta::ThinkingTokenCount`,
    // `delta.estimated_tokens()` shows progress while there is no text.
    Delta::Thought { thinking, signature, .. } => {}
    Delta::RedactedThought { signature } => {}
    Delta::Signature { signature } => {}          // signature of a complete thought
    Delta::CitationsDelta { citation } => {}      // when document citations are enabled
    Delta::Compaction { content, .. } => {}       // a whole summary (threshold compaction)
    Delta::Other(unknown) => {}                   // a type newer than the crate: unknown.kind()
    _ => {}                                       // #[non_exhaustive]
}
# }
```

## Stream error types (`stream::Error`)

Errors carry the offending SSE event for context where applicable. Every
variant, as a `match` (`#[non_exhaustive]`, hence the `_` arm; `skill_docs::tests`
fails until a new variant is named here):

```rust
use misanthropic::stream::Error;

# #[allow(unused_variables)]
# fn document(error: Error) {
match error {
    Error::Stream { error } => {}                   // SSE transport error
    Error::Parse { error, event } => {}             // JSON parse failed (raw event kept)
    Error::Anthropic { error, event } => {}         // API error over SSE (raw event kept)
    Error::MessageAssembly { message, delta } => {} // e.g. a delta before MessageStart
    Error::Delta { error } => {}                    // a delta could not be applied
    Error::JsonAssembly { message, index } => {}    // with_json(): bad element or truncated block
    Error::Unfinished => {}                         // it ended before message_stop: cut short
    Error::Unknown { error } => {}                  // deny_unknown(): what it was, by name
    _ => {}                                         // #[non_exhaustive]
}
# }
```

## Streaming with tool use

Use the `#[tool]` macro (default `derive` feature) to declare a typed tool,
then `with_message()` and dispatch from the final `Event::Message`. **Never run
a call on `Event::ToolUse`**: it fires as the block closes, *before*
`message_delta` carries the stop reason, and a `StopSequence` can cut a call
off mid-input. A `MaxTokens` clip never closes the call's block: it is never
shown, but `Event::Message` seats it closed, with its completed arguments —
as the non-streaming response does. (With `eager_input_streaming`, a number at
the very end of that input may itself be cut.)
`response::Message::tool_uses()` yields every call in the turn — parallel
calls included — and is empty unless the stop reason is `ToolUse`. See the
misan-messages-api skill for the full macro walk-through; the runnable example
is `misanthropic/examples/strawberry.rs`.

```no_run
use futures::TryStreamExt;
use misanthropic::{
    Id, Client, Prompt,
    prompt::message::{Content, Role},
    stream::{Event, FilterExt},
    tool::{Tool, tool},
};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
struct Calculate {
    /// Math expression to evaluate.
    expression: String,
}

struct Calculator;

#[tool]
impl Calculator {
    /// Evaluate a math expression.
    #[method]
    async fn calculate(
        &mut self,
        args: Calculate,
    ) -> Result<Content, Content> {
        let answer = "56088"; // your evaluation logic
        let _ = args.expression;
        Ok(answer.into())
    }
}

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;
let mut calculator = Calculator;

let mut chat = Prompt::default()
    .model(Id::Sonnet46)
    .add_message((Role::User, "What is 123 * 456?"))?;

for definition in calculator.definitions() {
    chat = chat.add_tool(definition);
}

let mut stream = Box::pin(
    client
        .stream(&chat)
        .await?
        .with_message(),
);

while let Some(event) = stream.try_next().await? {
    match event {
        Event::ToolUse { tool_use } => {
            // Assembled, but the turn's stop reason isn't in yet: show it,
            // don't run it.
            println!("\n[calling {}]", tool_use.name);
        }
        Event::Message { message } => {
            // The whole turn, stop reason included. Empty on a refusal.
            let mut results = Vec::new();
            for call in message.tool_uses().cloned() {
                // Typed dispatch (validates args for you).
                results.push(calculator.call(call).await);
            }
            // For multi-turn tool use: push `message`, then all `results` as
            // one user turn, then start a new stream. Here we just stop.
            let _ = results;
            break;
        }
        Event::ContentBlockDelta {
            delta: misanthropic::stream::Delta::Text { text }, ..
        } => {
            print!("{text}");
        }
        _ => {} // other events
    }
}
# Ok(())
# }
```

## `with_message` — full message assembly

Use `with_message()` to get a complete `response::Message` at the end of the
stream while still processing events as they arrive:

```no_run
use futures::TryStreamExt;
use misanthropic::{stream::{Event, FilterExt}, Client, Prompt, prompt::message::Role};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;

let stream = client
    .stream(Prompt::default().add_message((Role::User, "Hello!"))?)
    .await?
    .with_message();

futures::pin_mut!(stream);

while let Some(event) = stream.try_next().await? {
    if let Event::Message { message } = event {
        // Complete assembled message at stream end.
        println!("Complete: {message}");
        println!("Tokens used: {}", message.usage.output_tokens);
    }
}
# Ok(())
# }
```

Need to interrupt early and keep what was assembled so far? Use
`with_message_ip(&mut your_option)` instead and read your `Option<Message>`
after breaking out of the loop.

## `json_items` — incremental structured output

With `Prompt::structured_output` the response text block is schema-guaranteed
JSON. For a *list*, wrap the element type in `prompt::Items<T>` (the API
requires a top-level object schema) and consume each element the moment its
bytes arrive — no waiting for the message to finish. The runnable example is
`misanthropic/examples/triage_stream.rs`.

```no_run
use futures::TryStreamExt;
use misanthropic::{
    Client, Id, Prompt,
    prompt::{Items, message::Role},
    stream::FilterExt,
};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
struct Fact {
    claim: String,
    confidence: String,
}

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// Read the key from a file, never from an environment variable.
let mut key = std::fs::read_to_string("api.key")?;
key.truncate(key.trim_end().len()); // drop the trailing newline
let client = Client::new(key)?;

let prompt = Prompt::default()
    .model(Id::Haiku45)
    .structured_output::<Items<Fact>>()
    .add_message((Role::User, "Three facts about crabs."))?;

let facts = client.stream(&prompt).await?.json_items::<Fact>();
futures::pin_mut!(facts);

while let Some(fact) = facts.try_next().await? {
    println!("{fact:?}"); // printed as each element completes
}
# Ok(())
# }
```

The untyped layer is `with_json()`, which yields `Event::JsonObject { index,
value }` per completed element of the *outermost* array (the `Items` shape)
while passing all other events through — it also scans tool-input
`input_json_delta`s, so a list-shaped tool argument streams the same way.
Apply it upstream of `with_tool_use()` / `with_message()` (those consume the
input JSON deltas). A block that ends mid-value (e.g. `max_tokens`) yields
`Error::JsonAssembly`, a call cut off there included.

## Server-Sent Events (SSE) backend

Under the hood, `Client::stream` sends a POST with `stream: true` and wraps the
response `bytes_stream()` with `misanthropic::sse::events`. The `Stream` type
implements `futures::Stream` and handles SSE parsing, per-event JSON
deserialization, and error extraction automatically.

## Key design notes

- **`Stream` is `Send`** — it can be moved across tasks.
- **Rate limiting** is applied *before* the request (a client-side token
  bucket); there is no in-stream rate-limit filter to apply.
- **`FilterExt`** is auto-implemented for any
  `Stream<Item = Result<Event, Error>> + Sized + Send`, so combinators chain.
- **Error items in the stream** are Anthropic API errors delivered via SSE,
  carrying the raw `sse::Event`. HTTP-level errors are returned
  from `client.stream()` itself, before the stream begins.
- **Owned data, no lifetimes** — `Delta`, assembled `Message`/`tool::Use`, and
  the other public types own their data and carry no lifetime parameter, so
  they are already `'static`. There is no `.into_static()` to call.
