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

## What is not as captured

A capture is saved byte for byte, but for values that identify an account and
that the crate never reads:

- `request_id` in the error bodies (`files/not_downloadable.error.json`,
  `batches/cancel_ended.error.json`, `batches/delete_in_progress.error.json`,
  `batches/results_early.error.json`, `skills/only_version.error.json`,
  `stop/whitespace_stop.error.json`, `images/oversized.error.json`,
  `async/*.error.json`, `waiting/text_after.error.json`, and all of `errors/`
  and `threads/`) is
  `req_011CSYNTHETICSYNTHETIC00`.
- The encrypted blobs of web search carry the account's organization id in a
  readable header. Each that did is `c3ludGhldGlj` (base64 of `synthetic`):
  `encrypted_content` in `server_tools/web_search_result.json`,
  `web_search_dynamic_result.json`, `web_search.sse.stream.jsonl` and
  `web_search_dynamic.sse.stream.jsonl`, `encrypted_index` in
  `web_search.sse.stream.jsonl`, and `encrypted_stdout` in
  `encrypted_code_execution_result.json` and
  `web_search_dynamic.sse.stream.jsonl`. Likewise `encrypted_content` in
  `waiting/` and in `server_tools/advisor_redacted*`. So those turns can no longer be sent
  back to the API; the blobs are opaque to the crate.
- So does the `signature` of a thinking block from Haiku 4.5, which is
  replaced the same way in `context/clear_thinking.*`,
  `controls/thinking_titles.*` and `requests/clear_thinking.json`.
- `resumption/` holds what httpbin.org echoed to Anthropic's fetcher: every
  `origin` address is `192.0.2.1` and every AWS trace id is zeros. Its
  resumption tokens are `TOKEN`.

Do the same to a new capture before committing it (decode its base64 blobs to
look for a UUID).

## The coverage gate

`src/tests/wire_coverage.rs` is the forcing function that keeps this from
lapsing. It auto-discovers every fixture in `server_tools/` and `context/` (no
hand-maintained list) and:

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
| `count_tokens/plain.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured |
| `count_tokens/context_management.response.json` | live (as above, with a `clear_tool_uses_20250919` edit and `anthropic-beta: context-management-2025-06-27`) | captured (`context_management.original_input_tokens`; there was nothing to clear, so both counts are the same) |
| `headers/message.headers` | live (a message, Haiku 4.5, `curl -D`, 2026-12-23) | captured names and reset times, `request-id` and `anthropic-*` only; the ids and the limits' numbers are made up. A stream sends the same ones; a token count and the lists send no limits |
| `headers/fast.headers` | live (a message with `speed: "fast"`, Opus 5.5, `curl -D`, 2026-12-23) | captured, as above (the `anthropic-fast-*` limits come **in place of** the token ones, not beside them) |
| `models/list.response.json` | live (`GET /v1/models?limit=1000`, `curl`, 2026-12-23) | captured (`line`, `lifecycle`, `deprecated_at` and `retires_at`, `capabilities.async_tools` and `server_tools`, four thinking types; the page's `has_more`/`first_id`/`last_id`. The same bytes under both API versions. `web_search` under `server_tools`, `lifecycle` and the two dates are in the reference but not in the release notes) |
| `models/list_beta.response.json` | live (`GET /v1/models?limit=2` with `anthropic-beta: compact-2026-09-04,server-side-fallback-2026-07-01`, `curl`, 2026-12-23) | captured (`capabilities.compaction` and `allowed_fallback_models`, each absent without its flag, which the docs don't say; `has_more: true`) |
| `models/retrieve.response.json` | live (`GET /v1/models/claude-haiku-4-5`, `curl`, 2026-12-23) | captured (an alias answers with the dated id) |
| `batches/create.response.json`, `retrieve_ended.response.json`, `results.jsonl` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (batch A: one request that succeeded at `max_tokens: 1`, one that errored, for having no messages. An invalid request does not fail the submission. Times are written `+00:00`, not the docs' `Z`; an errored result's envelope adds `request_id` and the error `details`, both `null`) |
| `batches/cancel.response.json`, `retrieve_canceled.response.json`, `results_canceled.jsonl` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (batch B, canceled a second after submission: `canceling`, then `ended` with a `results_url` and both requests `canceled`. A second cancel while canceling answered the same) |
| `batches/list_after.response.json`, `list_before.response.json`, `list_empty.response.json` | live (`GET /v1/messages/batches?limit=1`, `curl`, 2026-12-23) | captured (`after_id` = B gives A; `before_id` = A gives B; `before_id` = B, the newest, gives an empty page with `null` ids) |
| `batches/delete.response.json` | live (`DELETE`, `curl`, 2026-12-23) | captured (the id under `message_batch_id` and, deprecated, `id`) |
| `batches/cancel_ended.error.json`, `delete_in_progress.error.json`, `results_early.error.json` | live (`curl`, 2026-12-23) | captured (400, 400 and 404: canceling an ended batch, deleting one in progress, and asking for results before the end) |
| `files/uploaded.json` | live (`POST /v1/files`, `curl`, 2026-12-23) | captured (a text upload with `expires_in_seconds: 3600`; API version 2026-10-21 and no beta header, like the rest of this group. Every file id in this group is of a tiny synthetic upload, since deleted) |
| `files/generated.json` | live (`GET /v1/files/{id}`, `curl`, 2026-12-23) | captured (a file the code execution tool made: `downloadable: true`, `expires_at: null`) |
| `files/list.json` | live (`GET /v1/files?limit=1`, `curl`, 2026-12-23) | captured (`{data, next_page}` with a `page_…` cursor) |
| `files/deleted.json` | live (`DELETE /v1/files/{id}`, `curl`, 2026-12-23) | captured (`file_deleted`, with an undocumented `file_id` that repeats `id`) |
| `files/not_downloadable.error.json` | live (`GET /v1/files/{id}/content` of an upload, `curl`, 2026-12-23) | captured (HTTP 400; also `error.details.error_code`) |
| `files/document.response.json`, `.sse.stream.txt` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (a file-backed document with citations: `char_location` carries `file_id`; request in `requests/file_document.json`, the streaming twin's plus `stream: true`) |
| `files/image.response.json`, `.sse.stream.txt` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (a file-backed image; request in `requests/file_image.json`) |
| `files/container_upload.response.json`, `.sse.stream.txt` | live (`code_execution`, Haiku 4.5, `curl`, 2026-12-23) | captured (a CSV given to the container, and the output file a command made of it; the upload block is not echoed; request in `requests/container_upload.json`) |
| `skills/created.json`, `version.json` | live (`POST /v1/skills` and `…/versions`, `curl`, 2026-12-23) | captured (a one-file skill sent with a `display_name`, and a second version of it; API version 2023-06-01 and no beta header, like the rest of this group. Every skill in it is synthetic and since deleted) |
| `skills/list.json`, `versions.json` | live (`GET`, `curl`, 2026-12-23) | captured (`limit=2` and `limit=1`. The versions' cursor is `sqd:…`, not `page_…`) |
| `skills/deleted.json`, `version_deleted.json`, `only_version.error.json` | live (`DELETE`, `curl`, 2026-12-23) | captured (the id under `skill_id` or `skill_version_id` and, deprecated, `id`; a `400` for a skill's only version) |
| `skills/custom.response.json`, `.sse.stream.txt` | live (`code_execution`, Haiku 4.5, `curl`, 2026-12-23) | captured (a pinned custom skill, read by the model; `container.skills` echoes the `skver_…`; request in `requests/custom_skill.json`) |
| `citations/pdf_file.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (`zorblax.pdf` by file id: `page_location` with `file_id`; request in `requests/file_pdf.json`) |
| `citations/search_result.response.json`, `.sse.stream.txt` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (`search_result_location`; request in `requests/search_result.json`) |
| `citations/content_with_image.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (custom content with an image between two texts: the image counts in the block indices, and an inline document's citation has **no** `file_id`, where the docs say `null`; request in `requests/content_with_image.json`) |
| `controls/thinking_titles.sse.stream.jsonl` | live (Haiku 4.5, `capture.sh`, `thinking-display-titles-2026-12-01`, 2026-12-23) | captured (`display: "titles"`: no new block or delta type — each title is one `thinking_delta` ending in a newline, among empty ones; request in `requests/thinking_titles.json`; replayed by `stream::tests::thinking_titles_assemble`) |
| `controls/thinking_titles.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (the same request not streamed: an empty, signed thinking block, as with `"omitted"`) |
| `controls/thinking_updates.sse.stream.jsonl` | live (Opus 5.6, `capture.sh`, `thinking-display-updates-2026-08-18`, 2026-12-23) | captured (`display: "updates"`: an empty reasoning block, then the note as a signed thinking block of its own before the `tool_use`. The model decides: on the same request it, Opus 5.5 and Sonnet 5.5 also wrote the note as `text`; request in `requests/thinking_updates.json`; replayed by `stream::tests::thinking_updates_assemble`) |
| `controls/binding_dropped.response.json` | live (Haiku 5.5, `curl`, `thinking-binding-controls-2026-08-01`, 2026-12-23) | captured (`prefix_mismatch_behavior: "drop_block"` after a `system` prompt was added: `input_transformations` with a `thinking_dropped`; request in `requests/binding_dropped.json`; replayed by `response::input_transformation::tests`) |
| `controls/binding_dropped.sse.stream.jsonl` | live (Haiku 5.5, `capture.sh`, 2026-12-23) | captured (the streaming twin: `input_transformations` in `message_start`'s message; replayed by `stream::tests::input_transformations_assemble`) |
| `controls/binding_allowed.response.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (the same history with the behavior unset: `thinking_mismatch_allowed`; request in `requests/binding_allowed.json`) |
| `controls/binding_other_model.response.json` | live (Sonnet 5, `curl`, 2026-12-23) | captured (`requests/binding_allowed.json` with `model: claude-sonnet-5`: `thinking_dropped`, `model_binding_mismatch`) |
| `requests/system_clear_at.json`, `requests/system_effort.json`, `requests/task_budget.json` | live (Haiku 5.5, `curl`, 2026-12-23) | request bodies the API took, with the betas `mid-conversation-system-clear-at-2026-08-21`, `mid-conversation-output-config-2026-07-01` and `task-budgets-2026-03-13`; the crate's own output is compared to them in `prompt::tests` and `prompt::output::tests` |
| `threads/create.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (`thread: create`, API version 2026-10-21: the ordinary response shape; its `id` is all that names the thread. request in `requests/create.json`) |
| `threads/continue.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (`thread: continue` with one new message, no `system`: the reply knows the first turn, and `usage.input_tokens` counts the stored conversation; replayed by `prompt::thread::tests`) |
| `threads/continue.sse.stream.txt` | live (Haiku 4.5, raw `curl` SSE bytes, 2026-12-23) | captured (its streaming twin, from another thread with the same turns; the id arrives in `message_start`) |
| `threads/not_found.error.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (HTTP 404, `details.error_code: thread_not_found`; the same plain body with `stream: true`; also what a continue request that starts with an assistant turn gets) |
| `threads/already_continued.error.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (HTTP 400, the same continue request sent twice) |
| `threads/fingerprint_mismatch.error.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (HTTP 400, the top-level `cache_control` changed from 5 minutes to 1 hour; adding or dropping a 5-minute one was accepted, against the docs) |
| `threads/unsupported_request.error.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (HTTP 400, `details.unsupported` beside the code; sent with the `context-management-2025-06-27` flag too) |
| `threads/requests/pause_resume.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured request (a `pause_turn` response is resumed with `messages: []`; answered with the rest of the turn. The response isn't kept: it is long and has no new shape) |
| `images/requests/oversized_error.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured request (a blank 2000x2000 PNG with `transformations.oversized_image: error`; `downsize`, `{}` and `null` were accepted, an unknown key or value refused) |
| `images/oversized.error.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (its HTTP 400, naming the size that fits; no `details`) |
| `documents/requests/content_string.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured request (a custom-content source whose `content` is a bare string) |
| `documents/content_string.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (its response: the string is cited as one block, `content_block_location` 0..1) |
| `interleaved_tool.prompt.json` | hand-built (request shape of the 9be105f generation-order probe: `zulu` required, `alpha` optional, `mike` required) | **not a capture** — a `Prompt` (request, not response) written to pin that a received interleaved tool schema deserializes and round-trips in `properties` order; Anthropic accepted this shape in the probe, but these bytes never crossed the wire |
| `thinking.sse.stream.txt` | docs (Anthropic's extended-thinking streaming example: the `msg_01...` id and the signature cut off with `...` are its placeholders) | **not a capture** — it ended without the blank line that ends the last event, so a strict SSE parser (the client's) never delivered `message_stop`; restored 2026-12-08, as every captured raw SSE fixture ends. `stream::tests::sse_fixtures_terminate_every_event` checks each raw SSE fixture |
| `sse.stream.txt` | live | captured |
| `server_tools/web_fetch_result.json` | live (`web_fetch`, Haiku 4.5) | captured (`caller` verified; no-citations doc shape; text data truncated) |
| `server_tools/web_fetch_pdf.json` | docs | **pending live capture** |
| `server_tools/web_fetch_error.json` | live (`web_fetch`, curl) | captured (tag verified vs #72) |
| `server_tools/web_search_result.json` | live (`web_search`, Haiku 4.5) | captured (`caller`, `page_age: null` verified; trimmed to 2 results) |
| `server_tools/web_search_dynamic_result.json` | live (`web_search_20260318`, Haiku 5.5, `curl`, 2026-12-23) | captured (dynamic filtering: `caller` is `code_execution_20260120` though the request declared no code execution tool; trimmed to 2 results) |
| `server_tools/web_fetch_dynamic_result.json` | live (`web_fetch_20260318`, Haiku 5.5, `curl`, 2026-12-23) | captured (dynamic filtering; same `caller`) |
| `server_tools/encrypted_code_execution_result.json` | live (`web_search_20260318`, Haiku 5.5, `curl`, 2026-12-23) | captured (code that called `web_search`: `encrypted_stdout`, a **clear-text `stderr`** traceback, and no `abort_reason`, unlike the plain result. Code that only calls `web_fetch` gets the plain one) |
| `server_tools/code_execution_file_output.json` | live (`web_fetch_20260318`, Haiku 5.5, `curl`, 2026-12-23) | captured (Python that wrote to `$OUTPUT_DIR`: `code_execution_output` + `file_id`) |
| `server_tools/text_editor_code_execution_view_image_result.json` | live (`code_execution_20260521`, Haiku 4.5, `curl`, 2026-12-23) | captured (`view` of a PNG: base64 `content`, and `num_lines`/`start_line`/`total_lines` are explicit `null`) |
| `server_tools/web_search_dynamic.sse.stream.jsonl` | live (`web_search_20260318`, Haiku 5.5, `capture.sh`, 2026-12-23) | captured (`encrypted_code_execution_result` streamed whole in a `content_block_start`; nested calls arrive with complete input and no deltas; also caught `usage.speed`; request in `requests/web_search_dynamic.json`) |
| `server_tools/web_fetch_dynamic.sse.stream.jsonl` | live (`web_fetch_20260318`, Haiku 5.5, `capture.sh`, 2026-12-23) | captured (request in `requests/web_fetch_dynamic.json`) |
| `server_tools/web_fetch_excluded.sse.stream.jsonl` | live (`web_fetch_20260318`, `response_inclusion: "excluded"`, Haiku 5.5, `capture.sh`, 2026-12-23) | captured (the nested `web_fetch` pair is absent, though `usage.server_tool_use` still counts it; request in `requests/web_fetch_excluded.json`) |
| `server_tools/web_search_error.json` | docs | **pending live capture** |
| `server_tools/tool_search_result.json` | docs | **pending live capture** |
| `server_tools/tool_search_error.json` | live (`tool_search_regex` with the pattern `(`, Haiku 4.5, `curl`, 2026-12-23) | captured (`invalid_tool_input` with an `error_message`, not the `invalid_pattern` once documented) |
| `server_tools/tool_reference.json` | docs | **pending live capture** |
| `server_tools/server_tool_use.json` | live (`web_search`, Haiku 4.5) | captured |
| `server_tools/ptc_tool_use.json` | live (programmatic tool calling, Sonnet 4.6) | captured (`caller` of `code_execution_20260120` verified; PTC is unavailable on Haiku) |
| `server_tools/code_execution_result.json` | live (programmatic tool calling, Sonnet 4.6) | captured (undocumented `abort_reason: null` verified; PTC completion block) |
| `server_tools/bash_code_execution_result.json` | live (`code_execution`, Haiku 4.5) | captured (`bash_code_execution` stdout/exit; in-band failure via `return_code`) |
| `server_tools/bash_code_execution_file_output.json` | live (`code_execution`, Sonnet 4.6) | captured (`bash_code_execution_output` + `file_id`; only surfaces for files written to `$OUTPUT_DIR`, not `/tmp`/cwd — see #32) |
| `fields/diagnostics_{model,system,tools,messages}_changed.response.json` | live (Haiku 4.5; `model` on Sonnet 4.6; `curl`, 2026-12-23) | captured (cache diagnostics: the `*_changed` reasons with `cache_missed_input_tokens`. Without a cache breakpoint a changed `system` came back as `diagnostics: null`, so the last three mark the user block; request in `requests/diagnostics_system_changed.json`, whose `previous_message_id` has expired; replayed by `response::diagnostics::tests`) |
| `fields/diagnostics_{previous_message_not_found,unavailable}.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (the two reasons without a token count: a made-up previous id, and an added `output_config.format`) |
| `fields/diagnostics_system_changed.sse.stream.jsonl` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (streaming twin: `diagnostics` arrives in `message_start`) |
| `fields/speed_fast.response.json` | live (Opus 5.5, no beta header, `curl`, 2026-12-23) | captured (`usage.speed: "fast"`; every response now reports `usage.speed`; request in `requests/speed_fast.json`) |
| `fields/container_skills.response.json` | live (`code_execution`, Haiku 4.5, `curl`, 2026-12-23) | captured (object `container` request loading the `xlsx` skill: the response's `container.skills` resolves the version; request in `requests/container_skills.json`; replayed by `response::message::tests::captured_container_skills`) |
| `fields/container_skills.sse.stream.jsonl` | live (`code_execution`, Haiku 4.5, `curl`, 2026-12-23) | captured (streaming twin, reusing that container by id and skills: `container` arrives in `message_delta`) |
| `fields/eager_tool.sse.stream.jsonl` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (`eager_input_streaming: true` on the tool; `input_json_delta`s arrive mid-argument) |
| `fields/eager_tool_clip.sse.stream.jsonl` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (the same call under `max_tokens: 45`: unlike a buffered call's, the input stops **inside a string**; request in `requests/eager_tool_clip.json`; replayed by `stream::tests::eager_tool_input_assembles`) |
| `async/results_before_status.json` | written by this crate at 1.0.0-alpha.30 (`d857ebb`), before `tool::Result` had a status | **not a capture**: the exact bytes results without a status must keep, or conversations already cached miss (replayed by `tests::async_tools::a_result_without_a_status_keeps_its_bytes`) |
| `async/wait.response.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (a first result with `status: "running"` is answered with a `wait` call, `input: {}`; request in `requests/async_running.json`; the `async/` files are replayed by `tests::async_tools`) |
| `async/wait_timeout.response.json`, `async/wait_timeout.sse.stream.jsonl` | live (Haiku 5.5, `curl` and `capture.sh`, 2026-12-23) | captured (told never to wait over 90 seconds: `input: {"timeout_seconds": 90}`; request in `requests/async_wait_timeout.json`) |
| `async/wait_fraction.response.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (asked for a timeout of 1.5: the model sent the **string** `"1.5"`, twice out of two) |
| `async/late.response.json`, `async/failed.response.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (answers to a late final result with no `status`, and to one with `status: "failed"`; requests in `requests/async_late.json` and `requests/async_failed.json`) |
| `async/{after_end,repeated,no_wait_tool,status_and_is_error,failed_empty}.error.json` | live (Haiku 5.5, `count_tokens`, `curl`, 2026-12-23) | captured (HTTP 400s: a result after the final one, two with no response between them, no wait tool in `tools`, both fields on one block, and a `failed` result with empty `content`) |
| `server_tools/text_editor_code_execution_create_result.json` | live (`code_execution`, Haiku 4.5) | captured (`create` → `is_file_update`) |
| `server_tools/text_editor_code_execution_view_result.json` | live (`code_execution`, Haiku 4.5) | captured (snake_case `num_lines`/`start_line`/`total_lines`, **not** the docs' camelCase) |
| `server_tools/text_editor_code_execution_str_replace_result.json` | live (`code_execution`, Haiku 4.5) | captured (snake_case `old_start`… diff hunk, **not** the docs' camelCase) |
| `server_tools/text_editor_code_execution_error.json` | live (`code_execution`, Haiku 4.5) | captured (undocumented `error_message`; bash error shape is the parallel `*_tool_result_error`) |
| `server_tools/memory_tool_use.json` | live (`memory`, Haiku 4.5) | captured (client-executed → plain `tool_use` not `server_tool_use`; `caller: direct` verified in both non-streaming and SSE) |
| `server_tools/mcp_tool_listing.json`, `mcp_tool_use.json`, `mcp_tool_result.json` | live (MCP connector, `mcp-client-2026-11-21`, Haiku 4.5, `curl`, 2026-12-23) | captured (from the public, tokenless `mcp.deepwiki.com`; the listing includes the disabled tools. `mcp_tool_use` has no `caller`; request in `requests/mcp.json`) |
| `server_tools/mcp_tool_result_error.json` | live (same, asked for a repository that doesn't exist) | captured (`is_error: true`; the turn goes on) |
| `server_tools/mcp_tool_result_image.json` | live (`mcp-client-2026-11-21`, Haiku 5.5, `curl`, 2026-12-23) | captured (a 497-byte test PNG from the public `huggingface.co/mcp`. Under an older header the image is a text block that says it was left out) |
| `server_tools/mcp.sse.stream.jsonl` | live (as `mcp_tool_use.json`, `capture.sh`, 2026-12-23) | captured (the listing and the result whole in their `content_block_start`, the call in `input_json_delta`s) |
| `server_tools/mcp_image.sse.stream.jsonl` | live (Haiku 5.5, `capture.sh`, 2026-12-23) | captured (an image in the result, and a pinned toolset: no listing; request in `requests/mcp_image.json`) |
| `server_tools/advisor{,_redacted}.sse.stream.jsonl` | live (`advisor`, Haiku 4.5 advised by Sonnet 4.6 / Haiku 5.5, `capture.sh`, 2026-12-23) | captured (the result block arrives whole in one `content_block_start`, plaintext or encrypted by advisor; `usage.iterations` with an `advisor_message` in `message_delta`; requests in `requests/advisor{,_redacted}.json`) |
| `server_tools/advisor_{result,redacted_result,error}.json` | live (`advisor`, Haiku 4.5, `curl`, 2026-12-23) | captured (the block alone; `stop_reason` only because the tool set `max_tokens`; the error is `max_uses_exceeded`; no `caller`, unlike the other server tools' results) |
| `server_tools/computer_tool_use.json` | live (`computer_toolset_20260801`, Haiku 5.5, `curl`, 2026-12-23) | captured (a member call: plain `tool_use` with `toolset_name`) |
| `toolsets/{computer,browser}_batch.{response.json,sse.stream.jsonl}` | live (Haiku 5.5, `curl` / `capture.sh`, 2026-12-23) | captured (five member calls in one turn; each input arrives in **one** `input_json_delta`, after an empty one; requests in `requests/{computer,browser}_batch.json`) |
| `toolsets/{computer,browser}_members.response.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (every member called, optional ones included; each must read as a `Known` command) |
| `toolsets/{computer,browser}_result.response.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (the turn after the batch was answered: `requests/{computer,browser}_result.json` is the conversation the API accepted, with a synthetic blank PNG and, for the browser, two `browser_state`s) |
| `toolsets/computer_{20250124,20251124}.response.json` | live (Haiku 4.5 / Sonnet 4.6, each with its beta flag, `curl`, 2026-12-23) | captured (the older single tool: `action` in the input, no `toolset_name`) |
| `toolsets/computer_unsupported.error.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (`computer_20251124` on a current model is a 400; `request_id` is synthetic, as in the next) |
| `toolsets/computer_no_toolset_name.error.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (a member's result without `toolset_name` is a 400) |
| `waiting/mixed.{response.json,sse.stream.jsonl}` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (a `web_search` and a client call in one turn, `stop_reason: tool_use`: the search waits for the client result; request in `requests/waiting_mixed.json`) |
| `waiting/answered.{response.json,sse.stream.jsonl}` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (the reply to the `tool_result` alone, which opens with the search's result; request in `requests/waiting_answered.json`; `encrypted_content` is synthetic) |
| `waiting/text_after.error.json` | live (`count_tokens`, 2026-12-23) | captured (text after the `tool_result` is a 400; so are a second user turn and an assistant turn without the search's result) |
| `toolsets/advisor_max_uses.response.json` | live (Haiku 4.5 advised by Sonnet 4.6, `curl`, 2026-12-23) | captured (two consultations under `max_uses: 1`; request in `requests/advisor_max_uses.json`) |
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
| `context/clear_tools.response.json` | live (Haiku 4.5, `context-management-2025-06-27`, `curl`, 2026-12-23) | captured (`clear_tool_uses_20250919` with every option: `context_management.applied_edits`; `usage.speed`; request in `requests/clear_tools.json`) |
| `context/clear_tools.sse.stream.jsonl` | live (its streaming twin; raw SSE wrapped line by line, as `capture.sh` does) | captured (`context_management` is `null` in `message_start` and arrives in `message_delta`, beside `delta` and `usage`) |
| `context/clear_thinking.response.json`, `.sse.stream.jsonl` | live (Haiku 4.5, 2026-12-23) | captured (`clear_thinking_20251015` applied, `clear_tool_uses_20250919` beside it not; the thinking blocks in `requests/clear_thinking.json` are the API's own) |
| `context/compact_on_demand.response.json` | live (Haiku 5.5, `compact-2026-09-04`, `curl`, 2026-12-23) | captured (a lone signed `compaction` block with `encrypted_content: null`, `stop_reason: compaction`, `usage.iterations`, no `context_management` key; request in `requests/compact_on_demand.json`) |
| `context/compact_on_demand.sse.stream.jsonl` | live (its streaming twin) | captured (the block arrives whole in `content_block_start`, no deltas) |
| `context/compact_replay.response.json` | live (Haiku 5.5, 2026-12-23) | captured (the reply to a conversation opening with that block; `usage.iterations` holds one `message`; request in `requests/compact_replay.json`) |
| `context/compact_tool_changes.response.json` | live (Haiku 5.5, plus `inline-tools-2026-09-15`, 2026-12-23) | captured (the block's `tool_changes`; the request declared a `get_weather` tool and removed it in a `system` message with a `tool_removal` block) |
| `context/compact_clipped.response.json` | live (Haiku 5.5, `max_tokens: 10`, 2026-12-23) | captured (no summary: empty `content`, `stop_reason: max_tokens`, still billed in `usage.iterations`; request in `requests/compact_clipped.json`) |
| `context/compact_threshold.response.json`, `.sse.stream.jsonl` | live (Haiku 5.5, `compact-2026-01-12`, 2026-12-23) | captured (an unsigned block, then the reply. Streamed: a start with `content: null`, then one `compaction_delta`; `message_start` reports the input *before* compaction, `message_delta` after). `requests/compact_threshold.json` holds one row of the log; the capture's had `Row 0` to `Row 6199`, space-separated, to pass the 50,000-token minimum |
| `context/compact_threshold_pause.response.json`, `.sse.stream.jsonl` | live (as above, with `pause_after_compaction` and `instructions`) | captured (the block alone, `stop_reason: compaction`; top-level usage 0, also in the stream's `message_delta`; `requests/compact_threshold_pause.json` is shortened the same way) |
| `context/compaction.json`, `compaction_unsigned.json`, `compaction_tool_changes.json` | the blocks of `compact_on_demand`, `compact_threshold_pause` and `compact_tool_changes`, byte for byte | captured (gated by wire coverage) |

| `resumption/clip_text.response.json`, `.sse.stream.jsonl` | live (Haiku 4.5, `curl`, 2026-12-23, beta `resumption-2026-10-08`) | captured (`max_tokens` inside a text block: `content` is empty and the text is in `incomplete_content`; streamed, `incomplete_content` stays `[]` and the block closes with `incomplete: true`, every delta has `replayed`, and `stop_details` has a `type`; request in `requests/resumption_clip_text.json`) |
| `resumption/clip_tool.response.json`, `.sse.stream.jsonl` | live (Haiku 5.5, `curl`, 2026-12-23, same beta) | captured (`max_tokens` inside a forced call: `incomplete_tool_use` with `tool_use_id` and `partial_json`, and **unlike without the beta the streamed block closes**; request in `requests/resumption_clip_tool.json`) |
| `resumption/pause_turn.response.json`, `.sse.stream.jsonl` | live (Haiku 4.5, `curl`, 2026-12-23, same beta) | captured, but for **the resumption token** (it was 2 kB) and what httpbin echoed, see above (`stop_details.resumption` of type `available`; request in `requests/resumption_pause_turn.json`) |
| `resumption/resumed.response.json` | live (Haiku 4.5, `curl`, 2026-12-23, same beta) | captured (the continuation of `pause_turn.response.json`, by its blocks in an assistant turn and its real token: `stop_details` is `{"type":"end_turn"}`) |
| `fallback/unused.response.json`, `.sse.stream.jsonl` | live (Sonnet 5.5, `curl`, 2026-12-23, beta `server-side-fallback-2026-07-01`) | captured (`fallbacks` set, the requested model answered: `usage.iterations` has one `message` step whose `model` is `null`; requests in `requests/fallback_default.json` and `requests/fallback_list.json`) |
| `fallback/answered.docs.json` | docs ("Server-side fallback responses", 2026-12-23) | **not a capture**: we don't provoke refusals to get one. The `fallback` block itself was accepted live in a request |
| `prewarm/written.response.json` | live (Haiku 5.5, `curl`, 2026-12-23) | captured (`max_tokens: 0` with a marked `system` of 420 synthetic rules, too long to keep: empty `content`, `stop_reason: max_tokens`, `output_tokens: 0` and the cache write; replayed by `response::message::tests::captured_prewarm_is_not_clipped`. A follow-up with automatic caching read that entry) |
| `prewarm/resumable.response.json` | live (Haiku 5.5, `curl`, 2026-12-23, beta `resumption-2026-10-08`) | captured (the same with `resumption` enabled and no marker: `incomplete_content: []`, `resumption` `unavailable`) |
| `batches/create_custom_id.response.json`, `results_custom_id.jsonl` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (a batch whose `custom_id`s are `my-first-request` and `order_42`, since deleted; replayed by `batch::tests::captured_custom_ids`) |
| `batches/custom_id_invalid.error.json` | live (`curl`, 2026-12-23) | captured (HTTP 400 for the id `has space`, with the API's pattern. A 65-character one and one given twice are refused too, the whole batch each time; `max_tokens: 0` is not, and that request errors in the results) |
| `fields/input_examples.response.json` | live (Haiku 4.5, `curl`, 2026-12-23) | captured (a custom tool with `input_examples`: an ordinary `tool_use`; request in `requests/input_examples.json`. The same tool without a `description` was accepted, with `null` for one refused, and an example that doesn't match the schema refused) |
| `errors/fallback_credit_token_invalid.error.json` | live (Opus 4.8, `curl`, 2026-12-23, beta `fallback-credit-2026-07-01`) | captured (HTTP 400 for a made-up `fallback_credit_token`, as a string or an object, `best_effort` too: that mode forgives a token the API can read. Without the beta, and to `count_tokens` with it, the field is an unknown input) |
| `fallback/credit_redeemed.docs.json`, `credit_not_applied.docs.json` | docs ("Fallback credit redemption" and `api/beta/messages/create`, 2026-12-23) | **not captures**: `usage` objects with `fallback_credit`, which takes the token of a real refusal |
| `controls/thinking_tokens.sse.stream.jsonl` | live (Haiku 4.5, `curl`, beta `thinking-token-count-2026-05-13`, 2026-12-23) | captured (`estimated_tokens` on each `thinking_delta`, a multiple of 50 or `null`, adding up to 600 where `usage` counts 719; request in `requests/thinking_tokens.json`. With `display: "summarized"` they are all `null`, and a response that isn't streamed has no such field) |
| `tool_changes/defined.response.json`, `.sse.stream.jsonl` | live (Haiku 5.5, `curl`, beta `inline-tools-2026-09-15`, 2026-12-23) | captured (a tool defined in a `system` message and another removed: the reply is an ordinary `tool_use` of the first; request in `requests/tool_changes.json`) |
| `requests/tool_addition_reference.json` | live (Haiku 5.5, `curl`, same beta, 2026-12-23) | captured request (a deferred tool offered by a `tool_addition` reference, and called) |
| `context/compact_tool_definition.response.json` | live (Haiku 5.5, `curl`, betas `compact-2026-09-04` and `inline-tools-2026-09-15`, 2026-12-23) | captured (`tool_changes` with a `tool_definition`, the removals first whatever their order in the request; request in `requests/compact_tool_changes.json`) |
| `context/compaction_custom_type.json` | live (Haiku 5.5, `curl`, the same betas, 2026-12-23) | captured (the block of a request whose definition had `"type": "custom"` and `"defer_loading": false`: both come back, and a block sent back with a `type` it came without, or with its `tool_changes` in another order, is a 400 `compaction_tool_changes_mismatch`; another key order is fine) |
| `errors/tool_reference_unresolved.error.json`, `tool_name_conflict.error.json` | live (Haiku 5.5, `curl`, same beta, 2026-12-23) | captured (HTTP 400, for a removal of a tool that isn't there and a definition under the name of a tool of another type; the second from `count_tokens`) |
| `errors/not_found.error.json`, `media_processing_failed.error.json`, `resumption_token_invalid.error.json` | live (`curl`, 2026-12-23) | captured (whole error bodies: `request_id` beside `error`, `details.error_code` in it, and for `media_processing_failed` the `paths` at fault) |

"pending live capture" fixtures are our best current guess from the docs and
round-trip cleanly against today's types; they should be replaced with real
Haiku captures (which may surface drift — that's expected and wanted).
