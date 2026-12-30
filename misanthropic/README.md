# `misanthropic`

[![Build Status](https://github.com/mdegans/misanthropic/actions/workflows/tests.yaml/badge.svg?branch=main)](https://github.com/mdegans/misanthropic/actions/workflows/tests.yaml?query=branch%3Amain)
[![codecov](https://codecov.io/gh/mdegans/misanthropic/branch/main/graph/badge.svg)](https://codecov.io/gh/mdegans/misanthropic)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)

Is an unofficial simple, ergonomic, async client for the Anthropic Messages
API.

- [Documentation](https://docs.rs/misanthropic)
- [Examples](https://github.com/mdegans/misanthropic/tree/main/misanthropic/examples)
- [Agent skills](https://github.com/mdegans/misanthropic/tree/main/.claude/skills):
  this crate, explained to a coding agent. Copy both directories into the
  `.claude/skills` of your own project.

## Install

```toml
[dependencies]
misanthropic = "1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
futures = "0.3" # to read streams
# For tools and structured output:
schemars = "1"
serde = { version = "1", features = ["derive"] }
```

The examples below read an API key from a file named `api.key`. Make a key in
the [Claude Console](https://platform.claude.com/settings/keys).

## Streaming

`Client::stream` returns a `futures::Stream` of events. The `FilterExt`
combinators reduce it to what you care about — here, text tokens as they
arrive:

```rust,no_run
use futures::TryStreamExt;
use misanthropic::{
    Client, Id, Prompt, prompt::message::Role, stream::FilterExt,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Read the key from a file, never from an environment variable.
    let mut key = std::fs::read_to_string("api.key")?;
    key.truncate(key.trim_end().len()); // drop the trailing newline
    let client = Client::new(key)?;

    let stream = client
        .stream(
            Prompt::default()
                .model(Id::Sonnet56)
                .system("You are a helpful assistant.")
                .add_message((Role::User, "Write a haiku about Rust."))?,
        )
        .await?
        // Just the text pieces, as owned `String`s.
        .text();

    // Print each token as it arrives, collecting the full reply.
    let haiku: String = stream
        .map_ok(|piece| {
            print!("{piece}");
            piece
        })
        .try_collect()
        .await?;

    Ok(())
}
```

## Tool use

The `#[tool]` macro turns an `impl` block into a typed tool: your argument
struct's `JsonSchema` becomes the wire definition (field docs become the
property descriptions the model reads), and dispatch is deserialized and
validated for you — no hand-parsing `serde_json::Value`:

```rust,no_run
use misanthropic::{
    Client, Id, Prompt,
    prompt::message::{Content, Role, UserMessage},
    tool::{Tool, tool},
};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
struct GetWeather {
    /// City name.
    city: String,
}

struct Weather;

#[tool]
impl Weather {
    /// Get the weather for a city.
    #[method]
    async fn get_weather(
        &mut self,
        args: GetWeather,
    ) -> Result<Content, Content> {
        Ok(format!("Sunny, 22C in {}", args.city).into())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Read the key from a file, never from an environment variable.
    let mut key = std::fs::read_to_string("api.key")?;
    key.truncate(key.trim_end().len()); // drop the trailing newline
    let client = Client::new(key)?;
    let mut weather = Weather;

    let mut chat = Prompt::default()
        .model(Id::Sonnet56)
        .tools(weather.definitions())
        .add_message((Role::User, "What's the weather in Paris?"))?;

    let message = client.message(&chat).await?;

    // Every call in the turn (parallel ones too); empty unless the turn
    // stopped for `tool_use` — a refused or clipped call never runs.
    let calls: Vec<_> = message.tool_uses().cloned().collect();
    if !calls.is_empty() {
        chat.push_message(message)?;
        let mut results = Vec::new();
        for call in calls {
            // Typed dispatch — bad arguments become a model-facing error.
            results.push(weather.call(call).await);
        }
        // Every result goes back in one user turn.
        chat.push_message(results.into_iter().collect::<UserMessage>())?;

        println!("{}", client.message(&chat).await?);
    }

    Ok(())
}
```

## Structured output

`Prompt::structured_output::<T>()` constrains generation (grammar-based
decoding, not prompting) to JSON matching `T`'s schema. Parse the reply with
`response.json::<T>()`:

```rust,no_run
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Read the key from a file, never from an environment variable.
    let mut key = std::fs::read_to_string("api.key")?;
    key.truncate(key.trim_end().len()); // drop the trailing newline
    let client = Client::new(key)?;

    let prompt = Prompt::default()
        .model(Id::Haiku55)
        .structured_output::<Triage>()
        .add_message((Role::User, "Checkout shows $0.00 on mobile Safari."))?;

    let triage: Triage = client.message(&prompt).await?.json()?;
    println!("{triage:?}");

    Ok(())
}
```

`Prompt::add_examples` adds few-shot exemplars that share the same schema, so
the constraint can't drift from the examples. For lists, `prompt::Items<T>`
pairs with the streaming `json_items::<T>()` combinator to consume each
element as it's generated.

## Features

- [x] Async but does not _directly_ depend on tokio
- [x] Typed tool use — the `#[tool]` macro generates schemas and dispatch
- [x] Server tools — web search, web fetch, code execution, tool search, the
  advisor, and programmatic tool calling
- [x] The MCP connector — remote MCP servers the API calls itself
- [x] Anthropic's client-executed tools — memory, text editor, and bash,
  with batteries included: filesystem backends and a hardened Docker
  sandbox (`mdegans/misan-bashd`)
- [x] Computer use and browser use — the toolsets and their typed commands;
  bring your own screen or browser
- [x] Async tools — running and late tool results, and the wait tool (the
  types and turn order; the loop is yours)
- [x] Structured output (grammar-constrained JSON), few-shot examples, and
  streaming JSON (consume list elements as they're generated)
- [x] Streaming responses with composable `FilterExt` combinators
- [x] Extended thinking, including adaptive thinking and effort control
- [x] Documents, search results and citations
- [x] The Files API: upload once, refer to a file by id
- [x] Agent Skills, and the Skills API to upload and version your own
- [x] Prompt caching
- [x] Message Batches — submit, poll, list, cancel, and delete
- [x] Models API, with each model's capabilities
- [x] Context editing and compaction, at a threshold or on demand
- [x] Server-side fallback, resumable turns, and message threads
- [x] Image support with or without the `image` crate
- [x] Markdown and HTML formatting of messages, including images
- [x] Dioxus support
- [x] [Sanitization](https://crates.io/crates/langsan) of input and output to mitigate [injection attacks](https://arstechnica.com/security/2024/10/ai-chatbots-can-read-and-write-invisible-text-creating-an-ideal-covert-channel/):
  the `langsan` feature, off by default as it can take a lot of harmless text
  with it: everything from the first disallowed character of a text to the last
  (`\r` is one) becomes `[N BYTES SANITIZED]`
- [x] Wasm support (without the Client itself, just the data structures and stream types, extensions, tools, and so on).
  For `wasm32-unknown-unknown`, add [`uuid`](https://docs.rs/uuid) to your own
  dependencies with a source of randomness: `features = ["js"]` in a browser
- [x] Custom request and endpoint support
- [x] A scripted, recording `MockTransport` for offline tests (`mock`
  feature)
- [x] JSON Schemas (`schemars`) for the request, response, and batch types,
  for documenting APIs that embed them (`json-schema` feature)
- [x] API keys zeroized on drop
- [x] Workload Identity Federation: short-lived tokens in place of an API key,
  renewed before they run out
- [ ] Amazon Bedrock support
- [ ] Vertex AI support

## FAQ

- **Why is it called `misanthropic`?** No reason, really. I just like the word.
  Anthropic is both a company and a word meaning "relating to mankind". This
  crate is neither official or related to mankind so, `misanthropic` it is.
- **Did you know Elon Musk called Anthropic misanthropic?** Not until recently
  and this crate predates that asshole's utterances on the topic.
- **Doesn't `reqwest` depend on `tokio`?** On some platforms, yes.
- **Can I use `misanthropic` with Amazon or Vertex?** Not yet, but it's on the
  roadmap. For now the `Client` does support custom endpoints and the inner
  `reqwest::Client` can be accessed directly to make necessary adjustments to
  headers, etc.
- **Does it retry?** No: `Error::is_retryable` says whether to, and
  `Error::retry_after` how long to wait if the API said so. The one exception is
  an access token that is refused, which is replaced.
- **Has this crate been audited?** No, but auditing is welcome. A best effort
  has been made to ensure security and privacy. The API key is zeroized on drop
  and any headers containing copies are marked as sensitive. TLS is by `rustls`,
  unless you turn that feature off.
- **Does it need system certificates?** No. With `rustls-tls` (on by default)
  the client trusts Mozilla's root certificates, compiled in, so a static
  binary works in a `FROM scratch` container. It leaves out
  one: Turkey's government CA (TUBITAK), which Mozilla trusts for `.tr` names
  only, a limit `reqwest` can't apply. To set a timeout, say, and keep all of
  that, make `Client::inner` with `Client::http_builder()`. To trust the
  platform's store instead, for example behind a TLS-inspecting proxy, set
  `Client::inner` to a `reqwest::Client` made from scratch, with a redirect
  policy that keeps the key on its host. That does not reach the token exchange of a `Federation`, which has a
  client of its own: to change every client, turn `rustls-tls` off and depend on
  `reqwest` 0.13 with its `rustls` feature.
