# Chat Frontend

The page of the [web chat](../README.md), built with Dioxus and Tailwind
CSS.

## Launching the App

Start the [backend](../backend/README.md) too; startup order does not
matter. In this directory:

```bash
dx serve --port 8080
```

and open <http://127.0.0.1:8080/chat/> (or `http://localhost:8080/chat/`).
Web only. The backend answers only pages from those two origins; served
from anywhere else, pass that origin to the backend with `--allow-origin`.

## What it shows

A banner (where the conversation came from, the model, message and tool
counts, the tool choice, whether server tools can run, where requests go
when not to Anthropic, the transcript file, notes on what was done to a
loaded prompt and what is not sent, how many messages are not shown, and
token usage), then the conversation as the backend's view has it: the last
`--recap` messages of a loaded prompt (never its opening message, unless
`--show-opening`) and everything after. The page never receives the rest.

- *Thoughts* and *Tool Use* appear only when the backend sends thinking
  (`--show-thinking`) or tool calls and results (`--print-tool-calls`);
  they hide and show them. *System* appears only with `--show-system`.
- *Save* downloads the whole `Prompt` from the backend.
- Drop a `.json` on the message box to load it as a saved `Prompt` (the
  backend checks it as it checks `--load`, and the page shows why one is
  refused). Images, PDFs and `.txt` files dropped there are attached to
  your next message.

## Troubleshooting

"Connecting..." for a long time means the backend is not running, not
reachable at `http://127.0.0.1:8079` (`src/client.rs`, `BACKEND`), or not
granting this page's origin (see `--allow-origin`).

## Tailwind

To modify the look and feel, use Tailwind CSS. The styles are in `input.css`
and the compiled CSS is committed at `assets/tailwind.css`, so you only need
the compiler to *change* styles — no Node/npm required:

1. Install the standalone Tailwind CLI (a self-contained binary; grab the
   v3.x release matching `tailwind.config.js`):
   https://github.com/tailwindlabs/tailwindcss/releases
2. Run it in this directory to start the watcher:

```bash
tailwindcss -i ./input.css -o ./assets/tailwind.css --watch
```

The chat's own additions (the banner, receipt turns) are plain CSS in
`assets/styling/chat.css`, which needs no compiler.
