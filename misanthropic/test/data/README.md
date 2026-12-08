# Wire fixtures

Captured request/response shapes from the Anthropic API, replayed offline so
the crate's (de)serialization is verified against the **wire**, not the docs.

This exists because the docs drift from the wire, repeatedly:

- `tool_search_requests` is absent from the wire entirely (#72).
- the web_fetch error tag is `web_fetch_tool_result_error`, not the documented
  `web_fetch_tool_error`.
- live result blocks carry an undocumented `caller` field.

Trusting the tool-reference docs has cost real debugging time. A captured
fixture turns "I'm certain something's wrong somewhere in here" into a
checklist that fails loudly in the offline gate (`just test`).

## The discipline

1. **Capture** the real shape from the live API (see below), once.
2. **Save** it here under a descriptive name. Non-streaming blocks → `*.json`.
   Streaming → `*.sse.stream.txt` (raw SSE, with `event:`/`data:` framing) or
   `*.sse.stream.jsonl` (wrapped: one `{"Ok": <event>}` / `{"Err": <error
   event>}` per line, **raw wire bytes inside the wrapper** — never
   re-serialized through our types, which would hide dropped fields). See
   *fixture formats* below.
3. **Replay offline** and assert an **exact** round-trip:
   - non-streaming: `crate::utils::roundtrip::<T>(include_str!(…))` —
     deserialize, re-serialize, assert value-equal to the captured bytes. Use
     `roundtrip_checked` for the non-panicking variant (collect many failures).
   - streaming: `crate::utils::roundtrip_sse(…)` asserts an exact per-line
     round-trip of an SSE-JSONL fixture and returns the events; or
     `stream::tests::mock_stream` (raw SSE) / `mock_stream_jsonl` to assert the
     **assembled** `Block`/`Message`.

## Fixture formats

| extension | contents | replayed by | what it guards |
| --- | --- | --- | --- |
| `*.json` | one response `Block` | `roundtrip` / `roundtrip_checked` | block (de)serialization, exact |
| `*.sse.stream.txt` | raw SSE bytes (`event:`/`data:` framing) | `mock_stream` | the SSE **parser** (framing → events) |
| `*.sse.stream.jsonl` | one `{"Ok": <event>}` / `{"Err": <error event>}` per line | `roundtrip_sse` / `mock_stream_jsonl` | event **and error** (de)serialization / assembly, exact |

**The wrapped jsonl format:** an SSE stream is `Result<Event, Error>` to
callers — **error** events (`{"type":"error",…}`) are the `Err` arm, not an
`Event` variant. The wrapper captures both arms in one file: `Ok` lines
round-trip as `Event`, `Err` lines as the typed wire error
(`stream::ErrorEvent`, requiring the `"type":"error"` tag). Errors are
captured errors-and-all on purpose — rate-limit/overloaded are intermittent
and hard to reproduce, so a stream that died mid-capture is *more* valuable,
not less. The round-trip is **exact for every wire event including deltas**
(`Delta::Text` serializes as the wire's `text_delta`; the bare `text` tag is
a legacy alias). Exactness here is the *drift detector*, not a functional
need — what we re-submit to the API is assembled blocks, which the `*.json`
round-trip already guards — so if a future wire shape can't round-trip without
contorting the types, prefer exempting it and asserting assembly instead.

## The coverage gate

`src/tests/wire_coverage.rs` is the forcing function that keeps this from
lapsing. It auto-discovers every fixture in `server_tools/` (no hand-maintained
list) and:

- round-trips each `*.json` as a `Block`, asserting exactness **and** that it is
  a wire-sourced block (a misfiled one fails);
- asserts every *wire-sourced* `Block` variant — and every known `Caller` shape
  — is covered by at least one fixture. Adding a `Block`/`KnownCaller` variant
  fails to compile (`BlockKind`/`KnownCallerKind` via `strum::EnumDiscriminants`)
  until it is classified in `needs_fixture`/`caller_needs_fixture`, and then
  fails the test until a fixture exists. **You cannot add a server tool without
  capturing it.**

Streaming coverage is **content-based**: every wire-sourced `BlockKind` must
arrive in the `content_block_start` of at least one captured stream fixture
(`streaming_block_coverage`). One captured stream covers every block it
contains — a single web_search stream covers both `ServerToolUse` and
`WebSearchToolResult` — so there is no file-per-block convention. Reported as
a pending list today; hard-gated once the #78 captures land.

The round-trip assertion is load-bearing: **no response type uses
`#[serde(deny_unknown_fields)]`**, so an undocumented, renamed, or mis-tagged
field is silently dropped on deserialize. Re-serializing and comparing to the
captured bytes is the only thing that catches that offline — a dropped field
makes the comparison fail.

## Capturing (Haiku, by preference)

Live capture is the source of truth. Use Haiku (`claude-haiku-4-5`) to keep it
cheap; server-tool shapes are model-independent. Either:

- **streaming:** `./capture.sh requests/foo.json [beta,beta…] > foo.sse.stream.jsonl`
  — curls the API with `stream: true` and emits the wrapped jsonl by pure text
  transform (raw bytes preserved, never parsed through our types). Keep the
  request body under `requests/` so the capture is reproducible.
- **non-streaming:** `curl` the Messages API directly with the matching
  `anthropic-beta` header and dump the JSON, or run an `#[ignore]`d capture
  test under `just test-ignored` (needs `misanthropic/api.key`) and copy the
  block out of the response.

When you replace a doc-derived fixture with a real capture, the round-trip test
will fail loudly if the wire disagrees with what we assumed — that failure *is*
the win; fix the types, then commit the real bytes.

## Provenance

| fixture | source | status |
| --- | --- | --- |
| `text.sse.stream.jsonl` | live (plain text turn, Haiku 4.5, `capture.sh`, 2026-06-09) | captured (baseline message envelope: `message.type`, `stop_details: null`, `usage.cache_creation`/`service_tier`/`inference_geo`, SSE whitespace padding; request in `requests/text.json`) |
| `redacted_thought.sse.stream.jsonl` | live | captured (text-delta tags restored to the wire's `text_delta` — the original capture had been normalized through the crate's own types to the legacy `text`; the lines are otherwise the captured bytes) |
| `system_after_server_tool.sse.stream.jsonl` | live (Opus 4.8, `capture.sh`, 2026-06-12) | captured (mid-conversation `system` turn after an assistant turn ending in `web_fetch_tool_result` — the **wire-legal** placement; the docs' "ending in server tool *use*" is wrong, the validator demands "ending in a server tool **result**", strict on the *last* block. Also caught undocumented `usage.output_tokens_details` in `message_delta`. Request in `requests/system_after_server_tool.json`) |
| `system_after_server_tool.response.json` | live (Opus 4.8, 2026-06-12) | captured (the non-streaming twin, full response envelope; `usage.output_tokens_details: {"thinking_tokens": 0}` sent even with thinking off; replayed by `response::message::tests::captured_response_roundtrip`) |
| `stop/stop_sequence_tool.response.json` | live (Haiku 4.5, `curl`, 2026-09-30) | captured (forced `write_file` call, `stop_sequences: ["print("]`: the match lands **inside the tool input** — the API closes the call as valid JSON truncated at the match, `{"path":"hello.py","contents":"import datetime\n"}`, `stop_reason: stop_sequence`, `stop_sequence: "print("`; request in `requests/stop_sequence_tool.json`; replayed by `response::message::tests::captured_turns_cut_a_call_short` and the `stop_sequence_cuts_a_call_short` chat scenario) |
| `stop/stop_sequence_tool.sse.stream.txt` | live (Haiku 4.5, raw `curl` SSE bytes, 2026-09-30) | captured (the streaming twin, same request plus `stream: true`: the truncated input still gets `content_block_stop`, so `with_tool_use` *shows* the call before `message_delta` says `stop_sequence`; replayed by `stream::tests::stop_sequence_in_tool_input`, per-event round-trip gated via `sse_jsonl`) |
| `stop/stop_sequence_text_tool.response.json` | live (Haiku 4.5, `curl`, 2026-09-30) | captured (`auto` tool choice, same stop: a text block, then the truncated call; request in `requests/stop_sequence_text_tool.json`) |
| `stop/stop_sequence_text_tool.sse.stream.txt` | live (Haiku 4.5, raw `curl` SSE bytes, 2026-09-30) | captured (its streaming twin — a separate generation, so the call's `contents` is `""` here; replayed by `stream::tests::stop_sequence_after_text` and the `stop_sequence_cuts_a_streamed_call_short` chat scenario) |
| `stop/clip_tool.response.json` | live (Haiku 4.5, `curl`, 2026-09-30) | captured (forced call, `max_tokens: 30`: `stop_reason: max_tokens` with input `{"path":"hello.py"}` — **valid JSON missing the required `contents`**; request in `requests/clip_tool.json`; the `clip_captured` chat scenario) |
| `stop/clip_tool.sse.stream.txt` | live (Haiku 4.5, raw `curl` SSE bytes, 2026-09-30) | captured (its streaming twin: the tool_use block **never gets `content_block_stop`** — the last `input_json_delta` leaves the object open — then `message_delta` `max_tokens` and `message_stop`. The turn assembles with the call closed — equal to the non-streaming twin's content but for the id — and nothing errors or dispatches; replayed by `stream::tests::clip_closes_the_open_call` and the `clip_captured_streamed` chat scenario) |
| `stop/clip_long_tool.response.json` | live (Haiku 4.5, `curl`, 2026-09-30) | captured (forced call writing a 200-word story, `max_tokens: 140` — clipped deep inside the `contents` string, yet the input is `{"path":"story.txt"}`: **a clip keeps only completed members**, dropping the one being generated whole, not cutting it off; request in `requests/clip_long_tool.json`; replayed by `response::message::tests::captured_clip_keeps_completed_members` and the `clip_captured_long` chat scenario) |
| `stop/clip_long_tool.sse.stream.txt` | live (Haiku 4.5, raw `curl` SSE bytes, 2026-09-30) | captured (its streaming twin: the `input_json_delta`s stop at the last completed member, `{"path": "story.txt"`, though 140 tokens were generated — the member in progress is never streamed — then no `content_block_stop`, `message_delta` `max_tokens`; closing its brackets gives the non-streaming twin's input; replayed by `stream::tests::clip_closes_the_open_call`) |
| `stop/whitespace_stop.error.json` | live (Haiku 4.5, `curl`, 2026-09-30) | captured (HTTP 400 `invalid_request_error` "stop_sequences: each stop sequence must contain non-whitespace" for `stop_sequences: ["\n"]` — the same plain JSON body with or without `stream: true`, no SSE; request in `requests/whitespace_stop.json`, reconstructed: `stop_sequence_tool.json` with `["\n"]` as the stop — the `auto` variant got the same 400; replayed by `client::tests::test_error_response_whitespace_stop`) |
| `interleaved_tool.prompt.json` | hand-built (request shape of the 9be105f generation-order probe: `zulu` required, `alpha` optional, `mike` required) | **not a capture** — a `Prompt` (request, not response) written to pin that a received interleaved tool schema deserializes and round-trips in `properties` order; Anthropic accepted this shape in the probe, but these bytes never crossed the wire |
| `thinking.sse.stream.txt` | docs (Anthropic's extended-thinking streaming example: the `msg_01...` id and the signature cut off with `...` are its placeholders) | **not a capture** — it ended without the blank line that ends the last event, so a strict SSE parser (the client's) never delivered `message_stop`; restored 2026-12-08, as every captured raw SSE fixture ends. `stream::tests::sse_fixtures_terminate_every_event` checks each raw SSE fixture |
| `sse.stream.txt` | live | captured |
| `server_tools/web_fetch_result.json` | live (`web_fetch`, Haiku 4.5) | captured (`caller` verified; no-citations doc shape; text data truncated) |
| `server_tools/web_fetch_pdf.json` | docs | **pending live capture** |
| `server_tools/web_fetch_error.json` | live (`web_fetch`, curl) | captured (tag verified vs #72) |
| `server_tools/web_search_result.json` | live (`web_search`, Haiku 4.5) | captured (`caller`, `page_age: null` verified; trimmed to 2 results) |
| `server_tools/web_search_error.json` | docs | **pending live capture** |
| `server_tools/tool_search_result.json` | docs | **pending live capture** |
| `server_tools/tool_search_error.json` | docs | **pending live capture** |
| `server_tools/tool_reference.json` | docs | **pending live capture** |
| `server_tools/server_tool_use.json` | live (`web_search`, Haiku 4.5) | captured |
| `server_tools/ptc_tool_use.json` | live (programmatic tool calling, Sonnet 4.6) | captured (`caller` of `code_execution_20260120` verified; PTC is unavailable on Haiku) |
| `server_tools/code_execution_result.json` | live (programmatic tool calling, Sonnet 4.6) | captured (undocumented `abort_reason: null` verified; PTC completion block) |
| `server_tools/bash_code_execution_result.json` | live (`code_execution`, Haiku 4.5) | captured (`bash_code_execution` stdout/exit; in-band failure via `return_code`) |
| `server_tools/bash_code_execution_file_output.json` | live (`code_execution`, Sonnet 4.6) | captured (`bash_code_execution_output` + `file_id`; only surfaces for files written to `$OUTPUT_DIR`, not `/tmp`/cwd — see #32) |
| `server_tools/text_editor_code_execution_create_result.json` | live (`code_execution`, Haiku 4.5) | captured (`create` → `is_file_update`) |
| `server_tools/text_editor_code_execution_view_result.json` | live (`code_execution`, Haiku 4.5) | captured (snake_case `num_lines`/`start_line`/`total_lines`, **not** the docs' camelCase) |
| `server_tools/text_editor_code_execution_str_replace_result.json` | live (`code_execution`, Haiku 4.5) | captured (snake_case `old_start`… diff hunk, **not** the docs' camelCase) |
| `server_tools/text_editor_code_execution_error.json` | live (`code_execution`, Haiku 4.5) | captured (undocumented `error_message`; bash error shape is the parallel `*_tool_result_error`) |
| `server_tools/memory_tool_use.json` | live (`memory`, Haiku 4.5) | captured (client-executed → plain `tool_use` not `server_tool_use`; `caller: direct` verified in both non-streaming and SSE) |
| `server_tools/web_search.sse.stream.jsonl` | live (`web_search`, Haiku 4.5, `capture.sh`, 2026-06-10) | captured (`server_tool_use` + `web_search_tool_result` + `citations_delta`; request in `requests/web_search.json`) |
| `server_tools/web_fetch.sse.stream.jsonl` | live (`web_fetch`, Haiku 4.5, `capture.sh`, 2026-06-10) | captured (`web_fetch_tool_result` with citations enabled + `citations_delta`; request in `requests/web_fetch.json`) |
| `server_tools/tool_search.sse.stream.jsonl` | live (`tool_search_regex`, Haiku 4.5, `capture.sh`, 2026-06-10) | captured (`tool_search_tool_result` with nested `tool_reference` — references never stream as their own content block — then a direct `tool_use` of the deferred tool, `caller: direct`; request in `requests/tool_search.json`) |
| `server_tools/code_execution.sse.stream.jsonl` | live (`code_execution`, Haiku 4.5, `capture.sh`, 2026-06-10) | captured (`bash_code_execution_tool_result` + 4× `text_editor_code_execution_tool_result` create/view/str_replace; request in `requests/code_execution.json`) |
| `server_tools/ptc.sse.stream.jsonl` | live (programmatic tool calling, Sonnet 4.6, `capture.sh`, 2026-06-10) | captured (PTC turn 1: `server_tool_use` via `input_json_delta`s, **complete** `tool_use` with `code_execution` caller in one `content_block_start`, **`container` in `message_delta`** — two wire shapes the docs don't mention; request in `requests/ptc.json`) |
| `server_tools/ptc_resume.sse.stream.jsonl` | live (programmatic tool calling, Sonnet 4.6, `capture.sh`, 2026-06-10) | captured (resumed PTC turn: `message_start` arrives **pre-populated** — content, `container`, `stop_reason` already set — then `message_stop`, no deltas at all) |
| `server_tools/code_execution_result.sse.stream.jsonl` | live (programmatic tool calling, Sonnet 4.6, `capture.sh`, 2026-06-10) | captured (final PTC turn: `code_execution_tool_result` completion block + text; produced by replaying the tool_result loop — see the `ptc` request and issue #78) |
| `server_tools/pause_turn.sse.stream.jsonl` | live (`web_fetch`, Haiku 4.5, `capture.sh`, 2026-06-10) | captured (12 forced-sequential fetches of tiny httpbin pages hit the server-loop iteration cap: 11 calls issued, 10 results, then `stop_reason: pause_turn`. **The turn pauses mid-call.** Tiny pages keep the echo under tier-1 TPM — a web_search pause echo was ~84k tokens and unresendable; request in `requests/pause_turn.json`) |
| `server_tools/pause_turn_resume.sse.stream.jsonl` | live (`web_fetch`, Haiku 4.5, `capture.sh`, 2026-06-10) | captured (the continuation: echo the assembled paused turn back, same tools, no new user message. `message_start` is **empty** — a fresh adjacent assistant turn, unlike the pre-populated PTC resume — it delivers the in-flight 11th result, runs the 12th fetch, ends `end_turn`) |
| `incremental/tool_items.sse.stream.jsonl` | live (Haiku 4.5, `capture.sh`, 2026-06-10) | captured (a tool call whose input is a **list of objects**, arriving as 21 `input_json_delta` frames split mid-token — the #58 incremental-parsing substrate; request in `requests/incremental_tool.json`) |
| `incremental/structured_items.sse.stream.jsonl` | live (Haiku 4.5, `capture.sh`, 2026-06-10) | captured (a structured-output (`output_config`) generation of the **same list-of-items schema**, arriving as JSON in plain `text_delta`s — #58's other flavor of incremental JSON; request in `requests/incremental_structured.json`) |

"pending live capture" fixtures are our best current guess from the docs and
round-trip cleanly against today's types; they should be replaced with real
Haiku captures (which may surface drift — that's expected and wanted).
