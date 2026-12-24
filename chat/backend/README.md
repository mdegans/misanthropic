# Chat Backend

A plain axum server holding one conversation with Claude for the
[frontend](../frontend/README.md). See [the chat README](../README.md) for
what it is for.

```sh
cargo run -p chat-backend -- --help
```

Build and run it alone (`-p chat-backend`). Built beside the rest of the
workspace (`cargo build` at the root, or `--all-features`), Cargo turns on
misanthropic's `langsan`, which rewrites text, and the backend then refuses
to start.

| Flag | |
|---|---|
| `--key-file PATH` | The API key's file (default `api.key`). Never read from the environment. Not needed with a loopback `--base-url`. |
| `--addr` | Where to listen (default `127.0.0.1:8079`, where the frontend looks). Loopback only, unless `--allow-non-loopback`. |
| `--allow-origin ORIGIN` | An origin the page is served from, granted by CORS (repeatable; default `http://127.0.0.1:8080` and `http://localhost:8080`). |
| `--base-url URL` | An Anthropic-compatible server instead (e.g. drama_llama's blallama). https, or http on this machine; the banner says where requests go. |
| `--load PATH` | Pick up a saved `Prompt`. Checked as described in the chat README. |
| `--model NAME` | Override the prompt's model (announced). A fresh chat is on `claude-haiku-5-5`. |
| `--max-tokens N` | Override the generation budget per request. |
| `--tool-choice auto\|any\|none\|method:NAME` | Override the tool choice, keeping the tool definitions. A loaded prompt with tools defaults to `none`. |
| `--clear-tools` | Strip the tools, tool choice and MCP servers. |
| `--recap N` | Loaded messages shown (default 1). |
| `--show-opening` | Let the recap reach a loaded prompt's opening message. |
| `--max-tool-calls N` | Client tool rounds per message (default 8). A server tool's pause is resumed and does not count. |
| `--dump [BASE]` | Save to `BASE.<timestamp>.json` (mode 0600) after every message's exchange, as the conversation then stands. BASE defaults to the loaded file's name, or `chat`, in the current directory. The tokens of MCP servers are left out. |
| `--show-system` | Offer a toggle showing the system prompt. |
| `--show-thinking`, `--print-tool-calls` | Send thinking, or tool calls and results, to the page. Without them none is sent. |
| `--log-level` | This program's log level (default `info`). |
| `--log-content` | Also log messages and request bodies. Off by default. |

Endpoints: `GET /events` (server-sent events: the view, then every change),
`POST /message`, `POST /load?name=…` (a saved prompt as the body),
`GET /prompt.json` (the whole prompt, as a download). Every request must
name this server by a loopback `Host` and its port, and every `POST` must be
`application/json`.

Tests: `just test-chat-backend` (`CHAT_BACKEND_STRICT=1 cargo test -p
chat-backend`) runs offline against `src/fake_anthropic.rs`.
`data/sample_transcript.json` is a synthetic transcript to try `--load` on
(regenerate with `CHAT_UPDATE_SAMPLES=1`).
