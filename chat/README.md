# Web Chat

A chat with Claude in the browser whose main use is talking to an agent
after its session: load the agent's saved `Prompt` and the conversation
picks up where the agent left off, in its own context. It is the web
counterpart of drama_llama's `chat` example, and takes the same flags where
there is one to take.

- [`backend/`](backend/README.md): a plain axum server. It holds the
  conversation, talks to Anthropic, and is the only thing that reads the API
  key (from a file).
- [`frontend/`](frontend/README.md): a Dioxus web page that shows the
  conversation and takes your messages.
- `model/`: the types the two share.

Both must be running. Startup order does not matter.

## Quick start

```sh
# the backend, built alone (pass --key-file, or run it where api.key is)
cargo run -p chat-backend -- --key-file /path/to/api.key
# the frontend, in chat/frontend
dx serve --port 8080
```

Open <http://127.0.0.1:8080/chat/>. With no `--load` it is a plain chat
on `claude-haiku-5-5`, with no tools.

## Talking to an agent after its session

Any saved `Prompt` (misanthropic's `Prompt`, serialized as pretty JSON) can
be picked up: one this page saved, or one an agent runner keeps of an
agent's session, such as a prompt log written at the end of each session.
Load it:

```sh
cargo run -p chat-backend -- --key-file /path/to/api.key \
    --load /path/to/saved-prompt.json --dump
```

or drop the file onto the page's message box.

What happens to it:

- **Checked first.** The file must be a `Prompt` that re-serializes to the
  bytes read and, if it is named `<sha256>.json`, must hash to its name.
  Anything else is refused, saying why.
- **Same context.** Its system prompt and tools are kept as they are, and
  the model it names is used unless `--model` overrides it (the banner says
  so).
- **Tools are shown, not run.** With tools, the tool choice defaults to
  `none`. Under `--tool-choice auto` (or `any`, `method:NAME`), every client
  tool call, and a call the transcript ended on, is answered with a fixed
  receipt (drama_llama's words): "Received. This transcript has been
  reseated for a post-run interview: …". Nothing reaches the systems the
  agent's tools once called.
- **Server tools do run under `auto`.** web_search and web_fetch execute on
  Anthropic's side as they would have for the agent, and the banner says
  when they can. A turn they pause is resumed, as is one the loaded prompt
  ends paused in. Their calls and results show as JSON under *Tool Use*
  (with `--print-tool-calls`). Those, and the request itself, are the only
  calls that leave the machine.
- **The page shows little.** An agent's private notes may ride in its
  opening message, so the page gets only the last `--recap N` messages
  (default 1), never the opening one unless `--show-opening`, and what is
  said after, and says how many it left out. Thinking, tool calls and the
  system prompt are not sent to it unless the backend runs with
  `--show-thinking`, `--print-tool-calls` or `--show-system`. The backend
  logs no conversation content unless `--log-content`.
- **Only this machine's frontend.** The backend binds to loopback, answers
  only requests addressed to its loopback name, takes only JSON `POST`s, and
  grants CORS only to the frontend's origins (`--allow-origin`), so another
  page in the same browser can neither read the prompt nor drive the chat.
- **Saved two ways.** *Save* downloads the whole `Prompt` from the backend
  (the page never holds it). `--dump` writes it, readable by you only, at
  the end of every message's exchange, as the conversation then stands, to
  `<name>.<timestamp>.json` in the backend's working directory. Either
  loads again. They can differ from the file you loaded in where the cache
  breakpoints sit (the backend moves a rolling one along the conversation)
  and in the tool choice, if you changed it; the messages are as sent.
- **The cache.** Anthropic caches the prompt's prefix, and the tool choice
  is part of it: the first request after loading with a tool choice other
  than the recorded one writes the cache afresh.

## Looking at the UI from a headless box

`scripts/ui_check.py` drives the frontend in a headless browser and saves
screenshots: standard-library Python speaking plain WebDriver HTTP to
`chromedriver`. Unpack the `linux64` `chrome-headless-shell` and
`chromedriver` zips of one [Chrome for Testing] version under
`~/.local/opt/chrome-for-testing/<version>/` (no root needed), serve the
frontend, then run steps in order:

```sh
python3 -I chat/scripts/ui_check.py http://127.0.0.1:8080/chat/ \
    --wait-css textarea.input-box \
    --type textarea.input-box "Hello" --enter textarea.input-box \
    --wait-text "Hello" --screenshot /tmp/chat.png
```

Other steps: `--click`, `--drop SELECTOR FILE` (as drag and drop does),
`--save-href SELECTOR PATH` (follows a link such as Save's),
`--scroll-bottom`, `--sleep`. `--print-text [SELECTOR]` prints the text the
page shows (or each matching element's; a field's value), so the replies can
be read without a screenshot. `--type-file SELECTOR PATH` types a file with
its line breaks as Shift+Enter, so a message of several paragraphs is sent
whole: `--type` would send it at its first newline (Enter sends; Shift+Enter
breaks the line). It refuses a file with a tab, which WebDriver types as Tab
and so leaves the box. It opens and fetches only http(s) URLs on this
machine. A wait that times out exits 1, naming the step, and saves what the
page showed as `<screenshot>.timeout.png`. Where unprivileged user
namespaces are blocked (Ubuntu 23.10+), Chrome's sandbox can't start: pass
`--no-sandbox`. `just chat-ui-check <url> <steps…>` runs the same script.

## What is tested

- `just test-chat-backend`, offline, against a fake Anthropic endpoint
  serving recorded and synthetic streams: a loaded prompt goes out as it
  came in (tools, system prompt, model, messages); the receipt, byte for
  byte, including for a dangling call and for calls under any stop reason;
  a forced choice; the round cap; paused turns resumed (and a loaded paused
  tail); server tool blocks seated unaltered and shown; refusals and failed
  requests undo the beat, and the dump follows; a clipped reply's notice;
  the dump's contents and mode; what the view and the stream withhold; the
  opening message kept back; drops, including a compact (non-pretty) one
  refused; Save's download; the load checks; the Host, content-type and
  origin checks over a real socket; the base-URL rule; and that text
  survives the build.
- The page with `ui_check.py`, against that fake and against Anthropic
  (`claude-haiku-5-5`). There are no automated frontend tests.
- Not yet: a real agent's saved prompt. `backend/data/sample_transcript.json`
  is synthetic.

[Chrome for Testing]: https://googlechromelabs.github.io/chrome-for-testing/
