# Examples

Runnable examples for the `misanthropic` crate. Unless its row says otherwise,
each asks for an API key on stdin and calls the live API, so running one costs a
few tokens.

Run with `cargo run --example <name>` plus the features it needs beyond the
default ones, or just enable everything. The `log` and `chat` features are
always on for the examples.

```sh
cargo run --example strawberry --all-features
# or, with only what the example needs:
cargo run --example strawberry --features markdown
```

Pass `-- --help` to see an example's own arguments, e.g.
`cargo run --example strawberry --all-features -- --help`.

Or use the `just run-example` recipe, which turns on every feature for you and
passes the rest through — `just run-example web_search "what's new?"`. Set
`RUST_LOG` (or pass `--verbose` where an example supports it) to see the
client's internal logs and the `Chat` loop's tracing: `RUST_LOG=debug just run-example bash_background`.

| Example | What it shows | Features to add |
|---------|---------------|----------|
| `strawberry` | **Typed tool use** via the `#[tool]` macro — a `count_letters` tool. The canonical tool example. | `markdown` |
| `python` | Tool use where the assistant calls a `python` tool to compute an answer. | `markdown` |
| `few_shot_triage` | **Few-shot prompting** + structured output — triage a free-text bug report into a structured form. | |
| `structured_commit_classifier` | Structured output — classify a unified diff into a commit message. | |
| `vote_intent` | Structured output — analyze a social-network post into a typed result. | |
| `message_threads` | A message thread: each turn sends only its new messages. | |
| `mid_conversation_system` | A mid-conversation `Role::System` message, on Opus 4.8. | |
| `interleaved_thinking` | Adaptive thinking, interleaved with tool calls. | |
| `triage_stream` | Structured output from a **stream** — each element of a list is printed as it completes. | |
| `tool_search` | The tool-search server tool over a large, `defer_loading` tool set. | |
| `web_search` | The `web_search` server tool. | |
| `web_fetch` | The `web_fetch` server tool, paired with `web_search`. | |
| `mcp_connector` | **The MCP connector** — the API calls a remote MCP server's tools itself. Reads a token for the server, if it needs one, from `MCP_TOKEN`. | |
| `advisor` | The advisor tool — a small model consults a more capable one mid-turn. | |
| `code_execution` | The `code_execution` server tool — bash + file editing in a sandbox container. | |
| `programmatic_tool_calling` | The `code_execution` tool calling a custom `.programmatic()` tool from inside the container (PTC). | |
| `memory` | **The memory tool** — a chat whose notes, in `./memories`, outlast it (`FsMemoryBackend`). | `memory-fs` |
| `text_editor` | **The text editor tool** — fixes a bug in a temporary directory (`FsEditorBackend`). | `text-editor-fs` |
| `bash` | **The bash tool** — writes and runs a script in a `DockerSandbox`. Needs Docker. | `bash-container` |
| `bash_background` | **Background jobs** with `RichBash` — a job that ends reports back by itself, with no polling. Needs Docker. | `bash-container` |
| `reminder` | **A tool that speaks up by itself** — it pushes notes into a `Chat` through a `Mailbox`. | |
| `files` | **The Files API** — upload a file, ask about it with citations, delete it. | |
| `skills` | **The Skills API** — upload an Agent Skill, let the model use it in the code execution container, delete it. | |
| `https_get` | **TLS check** — one HTTPS request with the `Client`'s own TLS setup and no API key, to see that a static binary works where it will run, such as a `FROM scratch` container. | |
| `federation_check` | **Workload Identity Federation** — check a setup of yours with one token exchange and one tiny request. Takes a config file and `--yes`, not an API key; refuses to run in CI. | |
| `neologism` | One `Client::message` call, as short as it gets. | |
| `batch_haiku` | **The Batch API** — submit many prompts at half price via `Client::tagged_batch`, poll with `Client::batch_poll`, match results back by id. (To list, cancel or delete batches, see the `batch` module's docs.) | |
| `prompt_caching` | **Prompt caching** with `CachedPrompt` — cache the crate's own docs as a frozen prefix, then watch `cache write` flip to `cache read` across turns. | |
| `compaction` | **Compaction on demand** — a chat that swaps its history for the API's signed summary once it grows past a limit, and carries on from it. | |
| `website_wizard` | **Streaming** with `Client::stream` — collects a generated HTML page. | |
| `swarm` | **A multi-agent swarm** — a dev team in miniature: boss coordinates, ant designs, wasp critiques, bee implements, moth QAs; one concurrent `Chat` loop each, wired by a `#[tool]` mail tool with a postage ledger only the human refills (`/grant`). Needs Docker. | `bash-container` |

## Shared helpers (`utils/`)

`examples/utils/` is a module pulled into each example with `mod utils;`. It
is not an example target (no `main.rs`) but its helpers are copy-pasteable into
real projects.

- **`api_key()`** (requires `client` feature) — acquires the Anthropic API key:
  tries `ANTHROPIC_API_KEY` first (with a privacy warning), then prompts and
  reads one line from stdin, then best-effort clears the key from the system
  clipboard if it looks like one (`sk-ant…`). Call this *before*
  `spawn_readline_loop` hands stdin to the line editor.

- **`Chat<State>` event loop + `spawn_readline_loop` / `Printer`** (requires
  `client` feature) — `Chat` drives the model to quiescence on each user beat,
  dispatches tool calls, and races tool-pushed notifications against user input.
  A turn it can't use — clipped at `max_tokens`, or a refusal that calls tools
  — ends `run` with a `chat::Error` handing everything back, and
  `error.resume(client)` carries on. The chat examples just report it (rerun
  with a larger `--max-tokens`); `swarm`'s workers resume, doubling a clipped
  worker's `max_tokens`.
  `spawn_readline_loop` runs `rustyline` on a dedicated thread so async output
  can print *above* the live prompt via the returned `Printer`.

- **`CommonArgs` / `ChatArgs` / `Args`** — shared clap flag groups. Flatten
  `CommonArgs` into an example's `Parser` and call `common.configure(prompt)` to
  apply `--model`, `--max-tokens`, and `--system` overrides while keeping the
  example's own defaults. `ChatArgs` adds `--max-tool-calls` and wires into
  `Chat` via `chat.configure(Chat::new(…))`. `Args` bundles both plus `--prompt`
  for examples that need nothing more.

For prose walkthroughs of the message and streaming APIs, see the agent skills
under [`.claude/skills/`](../../.claude/skills/), which are doc-tested so they
stay in sync with the crate.
