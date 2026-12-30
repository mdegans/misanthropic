---
name: misan-messages-api
description: >-
  Write Rust code against the `misanthropic` crate's non-streaming
  (`Client::message`) path — single messages, multi-turn chats, system
  prompts, thinking, structured output (`structured_output`,
  `add_examples`), tool use (the `#[tool]` macro and manual
  `CustomMethodDef`s), batches, files, and offline tests. Use
  when writing or editing Rust that calls the Anthropic Messages API through
  the `misanthropic` crate, or when the user mentions `misanthropic`,
  `Client::message`, or `Prompt`. For token-by-token streaming, see the
  misan-streaming-api skill instead.
---

# `misanthropic` — Non-Streaming (Message) API

> **Never read the API key from an environment variable**; read it from a
> file (or stdin) — environment variables leak to child processes and logs.

`misanthropic` is an unofficial, ergonomic, async Rust client for the
Anthropic Messages API. To read a stream, see the **misan-streaming-api**
skill. The guides beside this file go further; load the one you need:

- [AGENT_LOOPS.md](AGENT_LOOPS.md) — the `Chat` driver, or a loop of your own;
  async tools
- [CONVERSATIONS.md](CONVERSATIONS.md) — context editing, compaction, message
  threads, changing effort or tools partway, fallback models, resuming
- [SERVER_TOOLS.md](SERVER_TOOLS.md) — web search and fetch, code execution, MCP,
  tool search, the advisor
- [BATCHES_AND_FILES.md](BATCHES_AND_FILES.md) — Message Batches, the Files API,
  Agent Skills
- [MEMORY.md](MEMORY.md), [TEXT_EDITOR.md](TEXT_EDITOR.md), [BASH.md](BASH.md),
  [COMPUTER_USE.md](COMPUTER_USE.md) — Anthropic's tools that you run

API docs: <https://docs.rs/misanthropic>. Source:
<https://github.com/mdegans/misanthropic>.

## Cargo.toml

```toml
[dependencies]
misanthropic = "1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
# For tool arguments and structured output:
schemars = "1"
serde = { version = "1", features = ["derive"] }
```

### Features

On by default: `client`, `rustls-tls`, `batch`, `derive`, `schema-order`,
`schema-inline` and `schema-order-check`. Prompt caching, sending images and
beta flags need no feature.

| Feature | Adds |
|---------|------|
| `client` | `Client`. It does not build on wasm32: there, turn the defaults off. |
| `rustls-tls` | TLS by rustls, with Mozilla's root certificates compiled in. |
| `batch` | The Message Batches API. |
| `derive` | The `#[tool]` and `#[derive(ToolArgs)]` macros. |
| `schema-order-check` | Refuses a tool schema with a required property after an optional one. |
| `chat` | The `Chat` driver, an agent loop over any `Transport`. |
| `memory-fs`, `text-editor-fs`, `bash-container` | Client-executed tools with a backend. `memory`, `text-editor` and `bash` have the types alone. |
| `computer`, `browser` | The computer use and browser use toolsets. |
| `mock` | `MockTransport`, for offline tests. |
| `markdown`, `html` | Rendering of prompts and messages, as `markdown::Options::default().with_system()` and its other setters say. |
| `image`, `png`, `jpeg`, `gif`, `webp` | Encoding and decoding with the `image` crate. |
| `json-schema` | `JsonSchema` for the wire types, for an API that embeds them. |
| `log` | Logs, through the `log` crate. |
| `langsan` | Sanitizes text in requests **and** responses: everything from the first disallowed character to the last becomes `[N BYTES SANITIZED]`, which can be most of a document. `\r` is disallowed, so turn `\r\n` into `\n` first. |

## Quick start — single message

```no_run
use misanthropic::{Client, Id, Prompt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A key is exactly 108 bytes, so drop the trailing newline. `truncate`
    // keeps the one buffer, which the client takes over and zeroizes.
    let mut key = std::fs::read_to_string("api.key")?;
    key.truncate(key.trim_end().len());
    let client = Client::new(key)?;

    // `Prompt::user` can't fail. The builders that append (`messages`,
    // `add_message`, …) check the turn order, so they return a `Result`.
    let prompt = Prompt::user("What is 2+2?").model(Id::Opus56);
    let message = client.message(prompt).await?;

    // `response::Message` implements `Display` (prints content).
    println!("{message}");

    // Access fields:
    //   message.inner.content  — Content (Display, iterable over Blocks)
    //   message.model          — model::Model
    //   message.stop_reason    — Option<StopReason>
    //   message.usage          — Usage (usage.input_tokens, …)

    Ok(())
}
```

The other examples here take the `client` as given.

## The `Prompt` builder

`Prompt` is the request type. It defaults to `Id::Haiku55` (Claude Haiku 5.5)
and `max_tokens` 4096, so **set the model**, and more tokens for one that thinks,
as Haiku 5.5 does unless told not to (see *Thinking*). It is
`#[non_exhaustive]`: start from `Prompt::default()` or `Prompt::user(…)`, not a
struct expression. The builder methods return `Self`, and the fields are public,
so `prompt.system = None` works too.

```rust
use misanthropic::{Id, Prompt, prompt::message::Role};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let prompt = Prompt::default()
    // Set model — accepts Id, model::Model, or any string.
    .model(Id::Sonnet56)
    // System prompt — accepts &str, String, or Content.
    .system("You are a helpful assistant.")
    // Append to the system prompt.
    .add_system("Respond concisely.")
    .max_tokens(16_000)
    // Add a user message. A `Result`, as the turn order is checked (see the
    // design notes at the end).
    .add_message((Role::User, "Hello!"))?;
# let _ = prompt;
# Ok(())
# }
```

### Models

`.model(...)` takes an `Id` (`Id::Opus56` is `claude-opus-5-6`), a
`model::Model`, or, for a model the enum doesn't have, its id as a string. The
`Id` of a retired model is `#[deprecated]`. The full set is in the
[`Id` docs](https://docs.rs/misanthropic/latest/misanthropic/model/enum.Id.html);
`client.models()` asks the API, and says what each can do (`capabilities`,
`max_input_tokens`, `max_tokens`).

### Messages — generic conversions

Every message method (`add_message`, `push_message`, `messages`,
`add_messages`, …) takes `Into<Message>`, and `(Role, T)` is one for any
`T: Into<Content>`: a `&str`, a `String`, a `Block` or an array or `Vec` of
them, a `tool::Use`, a `tool::Result`, an `Image`, a `DocumentSource`, a
`SearchResult`, an uploaded `files::File`, and more. A `response::Message`
converts as it is. Write the short thing first: the conversion usually exists.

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

### Multi-turn conversation

```no_run
use misanthropic::{Id, Client, Prompt, prompt::message::Role};

# async fn run(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let mut chat = Prompt::default()
    .model(Id::Sonnet56)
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

### Images and documents

```rust,no_run
use misanthropic::{
    Id, Prompt,
    prompt::message::{Block, DocumentSource, Image, MediaType, Role},
};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// PNG, JPEG, GIF or WebP. Or `Image::from_url`.
let chart = Image::from_compressed(MediaType::Png, std::fs::read("chart.png")?);
// A PDF. Or `from_url`, and `from_text` for plain text.
let report = DocumentSource::from_file("report.pdf")?;
let prompt = Prompt::default().model(Id::Opus56).add_message((
    Role::User,
    [
        chart.into(),
        Block::document_with_citations(report),
        "Does the chart agree with the report?".into(),
    ],
))?;
# let _ = prompt;
# Ok(())
# }
```

To send a file more than once, upload it ([BATCHES_AND_FILES.md](BATCHES_AND_FILES.md)).
To have the model cite your own retrieval results, send
`message::SearchResult::new(source, title, chunks).with_citations()`, in a user
message or as a tool's result.

### Thinking

From Claude Opus 5 and Sonnet 5 on, models think unless told not to, and most
can't be told. Thinking counts toward `max_tokens`, and the first block of a
reply may be a `Block::Thought`, so look for the block you want, or print the
message, rather than take the first.

```rust,no_run
use misanthropic::{
    Client, Id, Prompt,
    prompt::{Effort, Thinking, ThinkingDisplay},
};

# async fn run(client: Client) -> misanthropic::client::Result<()> {
let prompt = Prompt::user("Is 1027 prime?")
    .model(Id::Opus56)
    .max_tokens(16_000)
    // The text of the thoughts is empty on newer models, unless asked for.
    .thinking(Thinking::adaptive().display(ThinkingDisplay::Summarized))
    // How much to think, call tools and write.
    .effort(Effort::High);

let message = client.message(&prompt).await?;
for thought in message.inner.content.thoughts() {
    println!("thought: {}", thought.text().unwrap_or("[redacted]"));
}
println!("{message}");
# Ok(())
# }
```

Seat a reply with its thoughts: they are signed, and a tool loop needs them.
What a model doesn't take is a 400
([the table](https://platform.claude.com/docs/en/build-with-claude/thinking/reference/configuration)):

- `Thinking::adaptive()`: Claude 4.6 and later.
- `Thinking::enabled(budget)`: Claude 4.6 and earlier, Haiku 4.5 among them.
- `Thinking::Disabled`: not on Opus 5.5 and 5.6, Sonnet 5.6, Fable or Mythos,
  which always think. Sonnet 5.5 has `Thinking::BetweenTools` instead.
- `temperature`, `top_p`, `top_k`: only the default from Claude 4.7 on.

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
`check_cache()` checks hand-placed markers the same way.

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

### Role-pinned messages — `RoleMessage<R>`

All message types are one generic struct, `RoleMessage<R>`: `Message` is
`RoleMessage<Role>`, its role known at run time, and `UserMessage`,
`AssistantMessage` and `SystemMessage` have it in the type. They serialize the
same, and each derefs to its `Content`, which derefs to `Vec<Block>`, so `len`,
`iter`, `push`, `cache`, … apply directly.

```rust
use misanthropic::prompt::message::{
    AssistantMessage, Message, Role, SystemMessage, UserMessage, WrongRole,
};

// From<&str>/String/Content, FromIterator<Block>.
let user = UserMessage::from("Hello!");
let reply = AssistantMessage::text("Hi — how can I help?");
let system: SystemMessage = "Prefer SI units.".into();
assert_eq!(user.len(), 1);

// Downcasting checks the role; `WrongRole` reports both sides.
let err: WrongRole =
    UserMessage::try_from(Message::from(reply)).unwrap_err();
assert_eq!(err.expected, Role::User);
assert_eq!(err.actual, Role::Assistant);
# let _ = system;
```

`SystemMessage` is a `Role::System` turn within the conversation, for Opus 4.8
and the Claude 5 models but Sonnet 5, which ignores it without an error.

## Tool use — the `#[tool]` macro (preferred)

The `#[tool]` macro (default `derive` feature) turns an `impl` block into a
typed tool: it generates the wire definitions from your argument struct's
`JsonSchema`, and gives the type a concrete `impl Tool` so dispatch is typed
and validated — no hand-parsing of `serde_json::Value`.

```no_run
use misanthropic::{
    Client, Id, Prompt,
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

# async fn run(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let mut weather = Weather;

// Register the generated definition(s). Methods are namespaced by the tool
// type, e.g. `Weather__get_weather` (the `__` separator).
let mut chat = Prompt::default()
    .model(Id::Sonnet56)
    .system("Use tools when appropriate.")
    .add_tools(weather.definitions())
    .add_message((Role::User, "What's the weather in Paris?"))?;

for _ in 0..8 { // a model that calls tools forever still stops
    let message = client.message(&chat).await?;

    // `tool_uses()` yields every call in the turn (parallel calls too) and is
    // empty unless stop_reason is ToolUse — never run calls from a Refusal /
    // MaxTokens turn (they can be cut short).
    let calls: Vec<_> = message.tool_uses().cloned().collect();
    if calls.is_empty() {
        println!("{message}");
        break;
    }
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
}
# Ok(())
# }
```

For more than a loop this simple, use the `Chat` driver
([AGENT_LOOPS.md](AGENT_LOOPS.md)).

Notes on the macro:

- Each `#[method]` becomes a real inherent method you can still call directly.
- `tool_use()` returns only the *last* call of a turn — complete only when
  parallel tool use is disabled.
- One `#[tool]` block can hold several `#[method]`s; each is namespaced
  `TypeName__method_name`. A `ToolBox` holds several tools, is a `Tool` itself,
  and adds its own segment: `toolbox__TypeName__method_name`.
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
  the model generates (see *Structured output*). The default-on
  `schema-order-check` feature rejects interleaving in what you author: a
  compile error under `#[derive(ToolArgs)]`; under `#[tool]`, which can't
  see its args' fields, a panic from `ToolArgs::definition` (so `add_tool`)
  at runtime, plus a generated `#[cfg(test)]` test per method that fails
  your `cargo test` first; and an `Err` from `MethodBuilder::build` (escape
  hatch: `build_unchecked`).
- The `Tool` trait also has optional `on_init` / `on_turn` / `on_teardown`
  hooks and `save_json` / `load_json` for state persistence.

## Tool use — manual `CustomMethodDef` (no macro)

When you want a hand-written schema, build a `tool::CustomMethodDef` with
`CustomMethodDef::builder(...)` and hand it to `add_tool`, or leave out
`build()` and hand the builder to `try_add_tool`, which validates it. A struct
literal won't compile, as it is `#[non_exhaustive]`.
`CustomMethodDef::simple(name, description)` makes a tool that takes no input.

```no_run
use misanthropic::{
    Client, Id, Prompt, json,
    prompt::{UserMessage, message::Role},
    tool::CustomMethodDef,
};

# async fn run(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let mut chat = Prompt::default()
    .model(Id::Sonnet56)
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
            // Optional setters — call only what you need:
            //   .strict(true)              grammar-constrained decoding
            //   .defer_loading(true)       defer schema (tool-search)
            //   .eager_input_streaming(true)  stream input unbuffered
            //   .input_examples([…])?      sample inputs, any `Serialize`
            //   .programmatic()            allow code-execution callers
            //   .cache()                   prompt-caching breakpoint
            .build()?,
    )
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
`ToolBuildError`:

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

## Anthropic's tools

Added with `add_tool` like your own, but by versioned name, with no schema of
your own. **Server tools** are run by Anthropic
([SERVER_TOOLS.md](SERVER_TOOLS.md)). The others you run: the model emits an
ordinary `tool_use`, for storage or a machine you control.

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

The backends of the first three drop into a `ToolBox`, which installs their
definition and routes their fixed bare name. Their configs take the same setters
as the server tools (`version`, `strict`, `allowed_callers`, `defer_loading`,
`cache`), plus `input_examples` of their typed `Command`, and `max_characters`
on `TextEditor`:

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

## Structured output

`Prompt::structured_output::<T>()` constrains the response (grammar-based
decoding, not prompting) to a single text block of JSON matching `T`'s
schema, generated via `schemars` and sanitized to Anthropic's supported
subset (`additionalProperties: false` added, `oneOf` → `anyOf`, numeric/
string range keywords stripped — see `prompt::output::sanitize_for_anthropic`).
Parse with `response.json::<T>()`, which refuses a reply that isn't finished
(`JsonError::Unfinished`: cut off at `max_tokens`, say), even if it parses:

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

# async fn run(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let prompt = Prompt::default()
    .model(Id::Haiku55)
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
  Two caveats — a *tool* call without `strict` isn't grammar-constrained, so
  smaller models sometimes wander; and `#[serde(flatten)]`ed fields carry no
  ordering guarantee.
- **Don't ask for the model's reasoning in a field** (`reasoning`, `thinking`,
  a scratchpad), nor in a tool's input: Claude 5 models may refuse
  (`RefusalCategory::ReasoningExtraction`). Turn on thinking for that, and ask
  for a short explanation if the reader needs one.
- **Few-shot**: `Prompt::add_examples([(input, output), …])` turns each
  `(impl Into<UserMessage>, T)` pair into a user/assistant exchange *and*
  seeds the schema from `T` — the constraint can't drift from the exemplars.
- **Lists**: the API requires a top-level *object* schema, so a list rides
  in `prompt::Items<T>` (`{"items": [T, …]}`). When streaming, pair it with
  `FilterExt::json_items::<T>()` to consume each element as it arrives.
- The model can decline with `StopReason::Refusal`; changing the schema
  invalidates the prompt cache for the thread, so keep it stable when
  caching matters.

## Error handling

`Client` methods return `client::Result<T>`, whose error is `client::Error`:

| Variant | Description |
|---------|-------------|
| `Error::Anthropic(AnthropicError::*)` | API error (see below) |
| `Error::HTTP` | Network / reqwest error |
| `Error::NonJsonResponse` | An error status without the API's JSON: a proxy or gateway answered |
| `Error::TooLong` | The answer is over `Client::buffer_limit`, 512 MiB unless you set it. Nothing the API sends is that long |
| `Error::Parse` | JSON (de)serialization failed |
| `Error::UnexpectedResponse` | Wrong response type, or a list that goes in circles (should not happen) |
| `Error::RemovedParameter` | The client's `ApiVersion` no longer has a parameter that is set; nothing was sent |
| `Error::InvalidInput` / `Error::PromptId` | An id or name that can't be one; nothing was sent |
| `Error::McpTokenLeftOut` | An MCP server's token was left out when the prompt was saved; nothing was sent |
| `Error::NoBatchResults` | The batch has ended and its results are gone |
| `Error::Unknown` | `deny_unknown()` refused the response. Never from the client itself |
| `Error::Credential` | No access token could be had (Workload Identity Federation): `credential::Error` says why |
| `Error::TokenRefused` | The API refused (`401`) an access token that should still be good, and no new one could be had |
| `Error::InsecureUrl` / `Error::UrlLogin` | An access token is never sent over plain `http` (but to this machine), nor to a URL with a user name or password |

Every `AnthropicError`, with its usual status (`#[non_exhaustive]`, hence the
`_` arm):

```rust
use misanthropic::client::AnthropicError;

# #[allow(unused_variables)]
# fn document(err: AnthropicError) {
match err {
    AnthropicError::InvalidRequest { .. } => {}    // 400
    AnthropicError::Authentication { .. } => {}    // 401
    AnthropicError::Billing { .. } => {}           // 402
    AnthropicError::Permission { .. } => {}        // 403
    AnthropicError::NotFound { .. } => {}          // 404
    AnthropicError::Conflict { .. } => {}          // 409
    AnthropicError::RequestTooLarge { .. } => {}   // 413
    AnthropicError::RateLimit { .. } => {}         // 429
    AnthropicError::API { .. } => {}               // 500
    AnthropicError::Timeout { .. } => {}           // 504
    AnthropicError::Overloaded { .. } => {}        // 529
    AnthropicError::Other { .. } => {}             // any other `kind`
    _ => {}                                        // #[non_exhaustive]
}
# }
```

The client doesn't retry: `is_retryable()` says whether the same request may
work, and `retry_after()` how long to wait first, if the server said so. Any
failed response can have that, a gateway's too:

```rust
use misanthropic::client::Error;

# fn handle(error: &Error) {
if error.is_retryable() {
    match error.retry_after() { // Option<Duration>
        Some(wait) => eprintln!("retry after {wait:?}"),
        None => eprintln!("retry, longer apart each time"),
    }
}
# }
```

An `AnthropicError` also has the `request_id()` to quote to support, `meta()`
with the rate limits left, and an `error_code()`, a typed `ErrorCode` that
names one cause (`ErrorCode::ThreadNotFound`). A 429 with
`ErrorCode::EnforcedSpendLimitReached` isn't retryable. To build an error by
hand, use `AnthropicError::new("not_found_error", "…")`.

## Client settings

```rust
use std::time::Duration;
use misanthropic::{ApiVersion, Beta, Client};

# fn configure(client: Client) -> Result<Client, Box<dyn std::error::Error>> {
let mut client = client
    // A beta feature's flag goes on the client, and is never added for you. A
    // string names one the enum doesn't have.
    .beta(Beta::ContextManagement)
    // The default is `2023-06-01`, which a later release may change.
    .api_version(ApiVersion::V2023_06_01)
    // Another server that speaks this API. Use https: an API key is sent over
    // plain http too, and others could read it.
    .base_url("https://gateway.example.com/anthropic")?;

// There is no timeout by default. Start from `http_builder`, which keeps the
// crate's root certificates, redirect policy and headers. (Plain http to this
// machine goes through `client.loopback` instead.)
client.inner = Client::http_builder()
    .timeout(Duration::from_secs(600))
    .build()?;
# Ok(client)
# }
```

`ApiVersion::V2026_10_21` has no `temperature`, `top_p` or `top_k`: the client
refuses a request that sets one. `client.count_tokens(&prompt)` says how many
input tokens a prompt has, before you send it.

**Raw JSON** works in place of a `Prompt`: `Client::message` and
`Client::stream` take anything `Serialize`, such as a `misanthropic::json!`. It
is for reproducing a payload, not for real code: nothing checks it before the
API does.

## Tests without the API

Take a `Transport` where you would take a `Client`, and hand your code a
`MockTransport` (feature `mock`, for `[dev-dependencies]`). It answers from a
script, in order, and records each request as the JSON that would be sent:

```rust
# #[cfg(feature = "mock")]
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use misanthropic::{Prompt, Transport, mock::{self, MockTransport}};

async fn ask<T: Transport>(api: &T, line: &str) -> Result<String, T::Error> {
    Ok(api.send(&Prompt::user(line.to_string())).await?.to_string())
}

let mock = MockTransport::new()
    .then("Hello!")
    // Also `mock::tool_use`, `mock::refusal` and `mock::max_tokens`.
    .then(mock::http_error(529, Some(3)));

# futures::executor::block_on(async {
assert!(ask(&mock, "Hi").await?.contains("Hello!"));
assert!(ask(&mock, "Hi again").await.unwrap_err().is_retryable());
assert_eq!(mock.requests()[0]["messages"][0]["role"], "user");
# Ok(())
# })
# }
# #[cfg(not(feature = "mock"))]
# fn main() {}
```

## Response structure

```text
response::Message
├── id: Cow<str>              — unique message ID
├── inner: AssistantMessage   — RoleMessage<markers::Assistant>, derefs to Content
│   ├── role: markers::Assistant
│   └── content: Content      — Display, iterable over Blocks
├── model: model::Model
├── stop_reason: Option<StopReason>    — every one is listed below
├── stop_sequence: Option<Cow<str>>
├── stop_details: Option<Box<StopDetails>> — why it refused, and what to do about it
├── container: Option<Box<Container>>  — code execution; pass to Prompt::container
├── diagnostics: Option<Box<Diagnostics>> — see `cache_miss_reason()`
├── context_management: Option<Box<ContextManagement>> — what context edits cleared
├── input_transformations: Option<Vec<InputTransformation>> — thinking dropped (beta)
├── incomplete_content: Option<Vec<IncompleteBlock>> — the open block of a resumable turn
├── unknown_deltas: Vec<Delta>         — streamed, and newer than this crate
└── usage: Usage                       — derefs to its counts
    ├── counts: TokenCounts            — Copy; add up with +=
    │   ├── input_tokens: u64
    │   ├── output_tokens: u64
    │   ├── cache_creation_input_tokens: Option<u64>
    │   ├── cache_read_input_tokens: Option<u64>
    │   ├── cache_creation: Option<CacheCreation>
    │   ├── output_tokens_details: Option<OutputTokensDetails>
    │   └── server_tool_use: Option<ServerToolUsage>
    ├── service_tier: Option<Cow<str>>     — capacity tier that served the request
    ├── inference_geo: Option<Cow<str>>    — region that served the request
    ├── speed: Option<Speed>               — speed it ran at (Standard | Fast)
    ├── iterations: Option<Vec<Iteration>> — per attempt or step; `billed()` sums them
    └── fallback_credit: Option<FallbackCreditUsage>
```

A content block of a type newer than this crate is a `Block::Other`, never an
error. It holds the JSON as it came, goes back so when the turn is seated, and
is never run as a tool call. `message.has_unknown()` says whether there is
one, or anything else kept without being understood: a citation, a caller, a
server tool's result, a stop reason. Don't run the tools of such a turn: you may
not see every call. `message.deny_unknown()?` refuses the response, naming the
type.

Three small request fields and where their answers land:

```rust
use misanthropic::{Prompt, prompt::{Diagnostics, Skill, Speed}};

let prompt = Prompt::user("Hi!")
    // Fast mode, on the models that have it. Read back `usage.speed`.
    .speed(Speed::Fast)
    // Load an Agent Skill into the code execution container (needs the
    // `code_execution` tool). Later: `.container(container)` with the
    // response's, which carries its id and skills.
    .container(Skill::anthropic("xlsx"))
    // Ask why the prompt cache missed. `default()` on the first turn, then
    // `&response`; read `response.cache_miss_reason()`.
    .diagnostics(Diagnostics::default());
```

Every `StopReason` (`#[non_exhaustive]`, hence the `_` arm):

```rust
use misanthropic::response::StopReason;

# #[allow(unused_variables)]
# fn document(reason: StopReason) {
match reason {
    StopReason::EndTurn => {}       // natural stopping point
    StopReason::MaxTokens => {}     // hit max_tokens — never dispatch its calls
    StopReason::StopSequence => {}  // a stop sequence was generated
    StopReason::ToolUse => {}       // wants a tool call — see `tool_uses()`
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

Whole programs, in
[`misanthropic/examples/`](https://github.com/mdegans/misanthropic/tree/main/misanthropic/examples),
whose README says what each shows and which features it needs. Read the one
closest to your task. Run one with `cargo run --example <name> --all-features`.

- Tools: `strawberry` (start here), `python`, `tool_search`, `memory`,
  `text_editor`, `bash`, `bash_background`, `interleaved_thinking`
- Server tools: `web_search`, `web_fetch`, `code_execution`,
  `programmatic_tool_calling`, `advisor`, `mcp_connector`
- Structured output: `few_shot_triage`, `structured_commit_classifier`,
  `vote_intent`, `triage_stream` (a stream)
- Conversations: `neologism` (one call), `website_wizard` (a stream),
  `message_threads`, `compaction`, `prompt_caching`, `mid_conversation_system`
- The `Chat` driver: `reminder`, `memory`, `bash_background`, `swarm`
- Other endpoints: `batch_haiku`, `files`, `skills`, `federation_check`

## Key design notes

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
- **Rate limits** are reported, not enforced: `message.meta()` (and
  `stream.meta()`) has the `request_id` to quote to support, and
  `rate_limits.{requests, input_tokens, output_tokens, …}`, each an
  `Option<RateLimit>` of `limit`, `remaining` and `reset`.
- **`Client` is cheap to clone** — it wraps `Arc`s internally.
- **Turn order is enforced (client-side)** — messages must alternate
  User/Assistant and the first must be User. Methods return `TurnOrderError`
  on violation. (Anthropic would take two user turns in a row; many compatible
  servers don't.) Exceptions:
  - an assistant turn holding a `Block::Compaction` may come first, and be
    followed by another;
  - a `Role::System` turn, on the models that have it, must follow a user turn
    (or a reply that ends in a server tool's result), and either end the array
    or precede an assistant turn;
  - two adjacent assistant turns are allowed when the first has a
    `ServerToolUse` or `McpToolUse` block: that is how a `PauseTurn` is resumed.

  `tool_result`s must **lead** their user turn, and every client `tool_use` must
  be answered in the next turn. A server tool called *beside* a client one
  waits: send the `tool_result`s and nothing else, and the reply opens with the
  server tool's result. `Prompt::unfinished_server_tool_uses()` is non-empty
  until then.
- **Owned data, no lifetimes** — a `Use`, a `Message` and the other public
  types own their data, so you can store them and send them between tasks. The
  text of a `Block::Text` is a `Text`: it derefs to `str`, and converts from and
  to a `String`.
- **Newer than the crate** — a value of the API's that this crate doesn't know
  is an `Other` (`Block::Other`, `StopReason::Other`, `Model::Other`, …), never
  an error, and goes back as it came.
