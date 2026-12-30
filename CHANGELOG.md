# Changelog

All notable changes to this crate are documented here. The format is loosely
based on [Keep a Changelog]. From 1.0.0 on, the crate follows [Semantic
Versioning]. Before it, breaking changes came in any release: they are collected
under **Breaking**, so that whoever comes from a pre-release has one place to
look.

Entries marked **Breaking** require a downstream change. Conventional-commit
`!` markers (`feat(x)!: …`) in the git history are the authoritative per-commit
record; this file aggregates them.

[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
[Semantic Versioning]: https://semver.org/spec/v2.0.0.html

## [Unreleased]

## [1.0.0] — 2026-12-30

**This is the first release since alpha.29.** Alpha.30 to alpha.36 were not
published separately: their sections below, breaking changes included, are part
of this one.

Fixes from a review of the whole crate before 1.0. Of the requests that none of
them is about, one thing differs on the wire: a `User-Agent` header.

### Security

- **HTML output no longer carries script URLs.** A link or image in `ToHtml`
  output whose URL is `javascript:`, `vbscript:`, `file:`, or `data:` other than
  a PNG, GIF, JPEG or WebP image now leads to `about:blank#blocked`. These are
  the schemes cmark's safe mode leaves out; any other is kept. With
  `ENABLE_HEADING_ATTRIBUTES`, a heading keeps its id, its classes and its
  `dir`, `lang`, `role` and `title`. Any other attribute is left out: `on*`
  ones run a script, and `style` loads what it names.
- **`FsMemoryBackend` no longer lets the model delete the whole memory root.**
  `delete /memories` removed the directory with everything in it, files the
  model can't see included. Deleting or renaming the root is now refused with
  `MemoryError::Root`.
- **`Error::NonJsonResponse` leaves out named secrets.** A proxy that quotes the
  request in its error showed an MCP server's `authorization_token` in the
  error's text, though the log line had it redacted. The value of any JSON key
  that names a token is now `[REDACTED]` in both.
- **Stray quotes no longer hide a secret from the redaction.** One unpaired `"`
  before the JSON, as in a proxy's plain text, made it miss every key after it.
- **Nor does JSON quoted inside a JSON string.** A proxy that quotes the request
  in the message of its own error, or a tool result that holds a response,
  showed the tokens in it, in the log and in `Error::NonJsonResponse`. They are
  redacted up to eight levels of quoting deep; a string with more in it is left
  out whole. A key and value that a text only talks about go too.
- **`cot`: a thought is no longer returned as speech** when an agent mixes tag
  kinds, or forgets a start tag before a later thought. The `dioxus` renderer
  hides thoughts by this.
- **A server can no longer fill the memory with an answer that never ends.** An
  answer, or one event of a stream, had no limit, and was kept for as long as it
  came. Each can now have 512 MiB, which holds the largest file the API keeps
  (500 MB). A longer one is the new `Error::TooLong`, or ends the stream in
  `stream::Error::TooLong`, and both name the limit and
  `Client::buffer_limit`, which sets another. Of a failed answer, 64 KiB are
  read, and its error says so if there was more.
- **What a server sends back in an error is scrubbed of all the request's secrets**,
  in case it ever echoes one, before it reaches an `Error` or the log. Only the
  client's own credential was looked for by its value. The tokens and URLs of
  MCP servers, and the fallback credit and resumption tokens, were known by
  their names in JSON alone, and not at all in an `AnthropicError` or an error of
  a stream. So a proxy that quoted the request in its message showed them. They
  are now found by their value too, in any text, escaped for JSON or HTML as
  well: in the message and the `details` of an API error, in what doesn't parse,
  and in what is no JSON. A token shorter than 8 characters goes only by its
  name. So do the values in the query of a `base_url`, which `Error::HTTP` no
  longer shows either. In a URL, what counts is a run of 16 characters, and
  neither the host nor a part of the path that is only words does.
- **An error about a reply names the kind of what didn't fit, not its content.**
  The errors of a stream's adapters, of `Prompt`, `Chat` and
  `response::Message::json` are made where the request is not known, so they
  showed whatever a server quoted, the client's key too: in their text, their
  `Debug` or their JSON. The content is still in their fields. A `delta` in the
  JSON is now a string, such as `"Delta::Text"`; `Debug` of a
  `TurnOrderError` is its text; and a name or an id of more than 64
  bytes, or with `sk-ant-` in it, is only its length.
- **`FsMemoryBackend` and `FsEditorBackend` follow no symbolic link below their
  root.** One there led the model out of it, to read, write and delete. A path
  that is a link or goes through one is now refused (`MemoryError::Symlink`,
  `EditorError::Symlink`), and a listing shows it as a link. The root itself can
  be one. This is no protection from another program that writes there.
- **`DockerSandbox` follows no redirect, uses no proxy and has limits.** What
  answers is in the container with whatever the model runs. An impostor of
  `bashd` could send the host's request on to any address the host reaches, or
  fill its memory. More than 64 MiB of output from one command is now an error
  (`bashd` itself stops at 10 MiB).
- **A list that goes in circles ends in an error.** `Client::models`,
  `batches`, `files`, `skills` and `skill_versions` were followed for as long
  as the server named a next page that was not the last one again. They now stop
  if a page has only what came before, or was already fetched, or after a hundred
  empty pages in a row.
- **`cot` takes one pass over the text.** Each thought searched all that was left
  for every tag, so 300 KB of `<think></think>` took 4 seconds, and ten times as
  much a hundred times as long.
- **The `bash` skill said the sandbox has no network access by default; it
  has.** Every `Network` mode of `DockerSandbox` lets the agent's commands reach
  the internet and your LAN, as the API docs already said. Restrict it on the
  host, or join a network of your own with `Network::Named`.

### Breaking

- **A value this crate doesn't know is an `Other` everywhere**, where it was an
  `Other`, a `Custom` or an `Unknown`. Renamed from `Custom`: `Model`,
  `model::Line`, `model::Lifecycle`, `Beta`, `Effort`, `InferenceGeo`, `BillTo`,
  `RedemptionMode`, `ContextEdit`, `batch::Status`, and the version of every
  predefined tool (`WebSearchVersion`, `BashVersion`, …). Renamed from
  `Unknown`: `Disposition`, `BatchResult`, `AnthropicError`, and the `Command` of
  the bash, memory, text editor, computer and browser tools. So are the
  `is_unknown()` of `Disposition` and `BatchResult`: `is_other()`. What is
  serialized is the same. `MethodDef::Custom` and `SkillSource::Custom` stay, as
  they mean what you made yourself, and so do the `Unknown` errors that report
  something unknown.
- **An MCP server's `authorization_token` is no longer serialized.** `[REDACTED]`
  stands in for it in a saved `Prompt` or batch. The `Client` puts the token into
  what it sends (all but a `request_raw` you fill yourself), so nothing changes
  on the wire. A prompt that is saved and loaded has lost its token: sending it
  is the new `Error::McpTokenLeftOut`, until you set the token again. To have it
  serialized, for a transport of your own, make it with
  `Token::new(token).serialized()`; a prompt with the token in it still loads.
- **`Prompt::seat` takes only the message.** The one that takes the buffer for
  system notes is `Prompt::seat_with`: rename the call, or drop a `&mut vec![]`.
  With no buffer, a note that would have to wait is a `TurnOrderError`.
- **`response::Message::json` refuses a reply that isn't finished**, with the new
  `JsonError::Unfinished`: one that stopped at `max_tokens`, the server timeout
  or the context window, that paused, or that is a compaction. It parsed what
  there was, which can be valid JSON and still not all of it.
- **The `langsan` feature is off by default.** It replaces everything from the
  first disallowed character of a text to the last, so two `\r\n` could take most
  of a document with them, and a changed prompt is a cache miss. Text is now sent
  and received as it is, invisible characters included. To sanitize it as before,
  turn the feature on:
  `misanthropic = { version = "1", features = ["langsan"] }`.
- **The `langsan` and `markdown` features no longer change the API.** Cargo
  turns a feature on for every crate in a build, so one that enabled either
  could break another that didn't. The text of a `Block::Text` (and of
  `IncompleteBlock::Text`) is the new type `Text` in both builds, where it was a
  `Cow<'static, str>` or, with `langsan`, a `langsan::CowStr`. It derefs to
  `str` and converts from and to a `Cow` and a `String`. Write `.into()` where
  you put a `Cow` in the field, `text.push_str(…)` for `text.to_mut().push_str(…)`,
  and `Cow::from(text)` where you need one. `Block::const_text`,
  `Message::HEADING` and `Content::SEP` are there with every feature set, and
  `exports::langsan` is gone, as nothing public uses it: depend on `langsan`
  yourself for more of it.
- **A stream that ends before `message_stop` ends in an error**, the new
  `stream::Error::Unfinished`, unless an error from the API or the connection
  came before. A proxy that closed the connection cleanly in the middle of a
  message left `text()`, `deltas()` and `json_items()` with half an answer and
  no sign of it. A replayed recording that was cut off ends the same way, and
  so does the stream of a compatible server that never sends `message_stop`.
- **`sse` has a limit on an event, and errors of its own.** `sse::events` yields
  `Result<Event, sse::Error<E>>`, where `E` is the byte stream's error:
  `Error::Stream` has that one, and `Error::TooLong` is the last item.
  `Parser::push` gives a `Vec<Result<Event, TooLong>>`. `Stream::new` takes what
  `sse::events` yields; for a stream of your own, `map_err(sse::Error::Stream)`.
  New: `Parser::with_limit`, `Parser::events`, `sse::DEFAULT_LIMIT` and
  `stream::Error::TooLong`.
- **The default model is Haiku 5.5**, where it was Haiku 4.5: `Id::default()`,
  `Model::default()` and `Prompt::default()`. It costs a tenth as much for
  prompts up to 100,000 tokens, but is another model. It counts about 30% more
  tokens for the same text. It thinks unless told not to, which counts toward
  `max_tokens` (4096 by default). It refuses a prefilled reply, and a
  `temperature`, `top_p` or `top_k` other than the default, and may decline a
  prompt that asks for its reasoning in the reply. For the model there was,
  `.model(Id::Haiku45)`.
- **`Prompt` is `#[non_exhaustive]`**, as the API adds fields to it. For
  `Prompt { system, ..Default::default() }` write
  `Prompt::default().system(…)`. Every field has a builder method, the new
  `Prompt::thread` among them (`cache_control` is set by `auto_cache`). The
  fields stay public, to be set in a `mut` prompt.
- **`Disposition` is `#[non_exhaustive]`**: a `match` on it needs a `_` arm.
  Name the cases you know, and in that arm do as for `Disposition::Other`:
  neither seat the turn nor run its calls.
- **`Client` is `#[non_exhaustive]`, and has new public fields.** They
  are `buffer_limit`, and `base`: the last `base_url`, so that the next one can
  take it out again. You can't build one by its fields any more, with `..client`
  or without. The fields stay public: make one with `Client::new` or
  `Client::from_credential`, then set them
  (`let mut other = client.clone(); other.credential = …;`).
- **`BatchResult` has a new variant, `TooLong`**, for a result over
  `Client::buffer_limit`, which goes for each result of a batch and not for all
  of them. The others are kept, and `Ready::iter_missing` has its prompt. Batch
  results are now read a line at a time, so the text of a large batch is no
  longer in memory beside its results. Match it and `client::Error::TooLong` with
  a `..`; for a test, there is `BatchResult::too_long(limit)`.
- **A body or event of more than 16 MiB is not in the log** of the `log` feature,
  nor in the error for an event that doesn't parse, only its length: that is the
  most that is searched for secrets. `Stream::record` still has it.
- **`with_tool_use` and `with_message` pass on `ContentBlockStop`** for blocks
  that are not calls. They took every one out of the stream, which no doc said.
  A call's own is still replaced by its assembled event.
- **Conversions and variants that were there by accident are gone**:
  - `HomeFs` is no longer `From<&str>`, which took any misspelling of `tmpfs`
    for a volume, on disk. `"tmpfs".parse::<HomeFs>()` is an `UnknownHomeFs`
    error for one, and `DockerSandbox::home_fs` takes a `HomeFs`.
  - `DeltaError` is no longer `From<String>`: write `DeltaError::Parse { error }`.
  - `DeltaError::OutOfBounds`, `stream::OutOfBounds` and
    `ApplyEventError::Unsupported`, which nothing returned. Drop the arms.
- **`Error::NonJsonResponse` has a new field**, `retry_after: Option<u32>`. Add
  it, or `..`, where you match on or build one.
- **`AnthropicError::RateLimit` and `Overloaded` have no `retry_after` field.**
  It is in `ErrorInfo`, for every kind of error. Read it with `retry_after()`;
  to build an error that has one, set `error.info_mut().retry_after`. The JSON
  is the same.
- **A `batch::Pending` serializes whole**, as `{"prompts": …, "meta": …}`, and
  deserializes, as `Prompts` do. It was written as its prompts alone, without
  the batch's id, so a saved one could not be polled. For what it was, serialize
  `pending.prompts()`. A saved `Ready` batch has the metadata too. To load a file
  from before: `Pending::new(prompts, client.batch_meta(id).await?)`.
- **The text of an `AnthropicError` has the status it came with**, not the one
  its kind usually has: `api error (503): …` for a 503. `Billing` and `Timeout`
  show theirs too, if they have one.
- **The id of a batch is a `BatchId`**, like `FileId` and `SkillId`, where it was
  a `String`: in `batch::Meta`, `batch::Deleted` and `Error::NoBatchResults`
  (which is there with the `batch` feature only). `Client::batch_meta`,
  `batch_results`, `batch_cancel` and `batch_delete` take `impl Into<BatchId>`:
  a `&Meta`, `&Pending`, `&Ready` or `&BatchId`, a `String`, or a `&'static str`.
  For a `&str` that lives shorter, write `id.to_owned()`; for the string of one,
  `id.as_str()`. `Meta`, `Pending` and `Ready` are no longer `AsRef<str>`.
  `Query::after` and `before` take `impl AsRef<str>`, and so any id. In JSON
  schemas, `BatchId` is now this one, and a prompt's own `batch::Id` is
  `BatchPromptId`.
- **`client::Error::BatchId` is `Error::PromptId`**, as it is about the id of a
  prompt in a batch, not that of a batch. Rename it where you match on it. In
  JSON its `type` is `prompt_id`, and its text says which id it means.
- **A list of files or skills that `has_more` and names no `next_page` is an
  error.** The API answers in that old shape to a client with the
  `files-api-2025-04-14` beta, and `Client::files()` ended after its first page
  as if that were all. Leave the beta out.
- **A second `Client::base_url` replaces the first**, path, query string and all,
  where it was added under it. The base's query string, which was dropped, is now
  sent with every request.
- **`Client::base_url` returns a `client::Result`**, like every other method,
  not a `reqwest::Result`. A bad URL is an `Error::HTTP` with the error it was;
  `?` works as before where the function returns `client::Error` or a boxed one.
- **`Block::merge_deltas` refuses tool input that isn't an object** (`[1]`), and an
  `input` that isn't one, with `DeltaError::Parse`. It returned `Ok` and dropped
  the input.
- **`FsMemoryBackend`'s `str_replace` and `insert` mind the extension allowlist**,
  as `create` and `rename` do. A file with another extension can still be viewed
  and deleted. To have it edited, add its extension with `with_extensions`.
- **`mock::http_error` makes a 402 an `AnthropicError::Billing` and a 504 a
  `Timeout`**, as the client does. Both were an `Other`.
- **`DockerSandbox::start` refuses a `tmp_limit` of 0**, and a `home_limit` of 0
  with a tmpfs home: to a tmpfs, that is no limit.
- **`tool::memory::Known`**: `StrReplace::new_str` is an `Option` (`None`
  deletes `old_str`), and `View::view_range` is `Option<[i64; 2]>`, where `-1`
  as the end reads to the end of the file. Both are forms the memory tool's docs
  allow, which were answered as unsupported commands.
- **`bash::Known::Restart` no longer parses from `{"restart": false}`.** With a
  `command` beside it, that is now a `Run`; before, it restarted the session,
  stopped its background jobs and never ran the command. The fix inside the
  sandbox needs the `misan-bashd` image of this release.
- **The render options are `#[non_exhaustive]`**: `markdown::Options` (which is
  `html::Options`), `dioxus::Options` and the enums in `dioxus::opts`, so that
  there can be more of them. For `Options { attrs: true, ..Default::default() }`
  write `Options::default().with_attrs()`, or set the field of a `mut` one. New:
  `with_inner`, `with_attrs` and `with_heading_level`, and a setter per field of
  `dioxus::Options`: `Options::default().thought(opts::Thought::Hidden)`. A
  `match` on one of the `opts` needs a `_` arm.
- **`ToolBox::load_json` keeps the box's own name**, where it took the saved
  one. A box renamed since the save offered methods it didn't route, so every
  call to a custom tool failed.
- **A foreground bash command is over when its shell exits**, not when
  everything it started has closed its output. What it leaves behind (`server
  &`) lives on, its later output is discarded, and `ExecResult::advice` says so.
- **The types a bash sandbox answers with are `#[non_exhaustive]`**:
  `ExecResult`, `Ready`, `Outcome`, `Chunk`, `ProtocolError` and `Reply` of
  `tool::bash`, so that they can grow. In a `BashSandbox` of your own, write
  `ExecResult::default().stdout(out).exit(0)` and
  `Ready::new(version, "/bin/bash", false)` for the struct expressions. New for
  a daemon: `Chunk::new`, `ProtocolError::new`, and the setters of `Outcome`. A
  `match` on `Reply` needs a `_` arm.
- **`BashSandbox::kill` of a job that has already ended is an error** with
  `DockerSandbox`. It reported success, having signalled nothing.
- **`DockerSandbox::start` fails when the `setup` script does.** It carried on
  without what the script was to install. The script's exit code is its last
  command's, so begin one of several commands with `set -e`.
- **`BashTool` adds a line to the system prompt** when it starts: that each
  command runs in a fresh shell, and what persists. Models know the predefined
  `bash` tool as one shell that lives on, and its definition takes no
  description. The line is added once, also when a saved prompt is resumed.
- **`openai`: a failed tool result's text begins with `Error:`**, unless it did
  already. The format has no error flag, so `is_error` was dropped, and a
  failure looked like a success. Images in a result are still left out.
- **`openai`: arguments of a tool call that are JSON but no object** (`null`,
  `[1]`) are kept as the string they came as, like those that are not JSON. A
  `null` was a `null` input.
- **`exports::base64` and `exports::pulldown_cmark_to_cmark` are gone**, and no
  public type holds one of theirs, so that either can be updated in any release.
  `ImageDecodeError::Base64` has an opaque `Base64Error`, and
  `markdown::Error` is no longer `From` the writer's error. Depend on the crates
  yourself if you use them; to send a PDF you have in memory, there is
  `DocumentSource::from_pdf(bytes)`. The crate docs now list the dependencies
  that are part of the API.
- **There are no `pulldown-cmark` and `xml-rs` features**, which nobody meant to
  offer: turn on `markdown` or `html`.
- **The Claude 3.x `Id`s are `#[deprecated]`**: Anthropic's own API has retired
  them. They still compile, with a warning. For a platform that still serves
  one, pass its id there as a string: the spelling may differ, as Amazon
  Bedrock's `anthropic.claude-3-haiku-20240307-v1:0` does.

### Changed

- **`Model::supports_system_role` is true for Opus, Sonnet and Haiku 5.5, Opus and
  Sonnet 5.6, and Fable 5.1 and 5.2**, each seen to honor a system message in the
  middle of a conversation. `Prompt::resolve_role`, and with it the notifications
  that `Chat` seats, now use one there, where it was a user turn.
- **Every request carries `Client::USER_AGENT`.** None had a `User-Agent`.
- **`Client::http_builder()`** is the `reqwest::ClientBuilder` that
  `Client::inner` is made with. Set a timeout on it, say, and keep the
  compiled-in roots, the redirect policy and the headers. The docs had some 20
  lines to copy for that.
- **The docs on docs.rs show every feature**, where they left out `markdown`,
  `html`, `dioxus`, `openai`, `mock`, `cot`, `notepad` and the tools for bash,
  memory, text editing, computers and browsers, and mark what needs which.
- **`Error::retry_after()`** says how long any failed response asks to wait, the
  API's or a gateway's. Also new: `ErrorInfo::retry_after` and
  `credential::Error::retry_after()`.
- **`Chat` keeps the container a turn's code ran in** for every later turn, in
  `Prompt::container`. `Chat::fresh_container` starts the next user turn in a new
  one, with the same skills.
- `RichBash`'s `run` tells the model to keep state in files, as shell state
  doesn't persist between commands.
- **The `misan-messages-api` skill is half as long.** What few programs need is
  in guides beside it (`AGENT_LOOPS.md`, `CONVERSATIONS.md`, `SERVER_TOOLS.md`,
  `BATCHES_AND_FILES.md`), so copy the whole directory. New in it: thinking,
  images, client settings and offline tests.
- The examples' `--model opus`, `sonnet` and `haiku` mean Opus 5.6, Sonnet 5.6
  and Haiku 5.5.
- A `str_replace` in the memory tool or the text editor whose text is found more
  than a hundred times lists the first hundred lines, and says how many more.
- **Bash results say more to the model**: when output was cut at the size limit,
  whether a background job still runs or how it ended (`check_output` and `poll`
  read "started background job" for both), and in a completion note whether the
  job timed out. `ExecResult::render_poll` renders a look at a job.
- `Client::request` returns a whole message as one if a server ignores `stream:
  true`; `Client::stream` is then an `Error::UnexpectedResponse`.
- The `python` and `website_wizard` examples use current models, and `python` no
  longer shows the model replies with `<thinking>` tags.
- The docs no longer suggest the `cot` feature, with a system prompt that asks for
  `<thinking>` tags, in place of `Prompt::thinking`. Current Claude models may
  decline such a prompt. The feature, which is off by default, only reads the tags
  that models on other servers write, and its docs now warn against using it with
  Anthropic's.
- `just fuzz` runs twelve targets, from two: whole replies and errors, prompts,
  `with_json`, OpenAI chunks, thoughts, Markdown and HTML, tool commands, the
  filesystem tools and the client over a socket are new. `just fuzz-night` goes
  on after a crash, and sums up what it found. The build now checks for
  overflows, which it let pass.
- CI: a failed `cargo audit` blocks the merge, and a change to `bashd/`, the
  `Dockerfile` or `Cargo.lock`, which the sandbox image is built with, needs a
  release.

### Fixed

- **A tool result in an assistant turn no longer ends the conversation.** The
  API takes one in user turns only, so a server's reply that has one, once
  seated, had every later request refused. It is now refused where it would come
  in, with the new `TurnOrderError::MisplacedToolResult`: by `seat`,
  `push_message`, `resume` and `handle_stream_event`. `check_turn_order` finds
  one that is there already.

Thoughts, rendering and counts:

- **`cot` no longer panics or hangs on tags of your own.** An end tag that
  overlaps its start tag, or an empty tag, did one or the other. An empty tag is
  now never found, one string can both start and end a thought, and the two lists
  can differ in length (which panicked in debug builds). The default tags split a
  text as before.
- **Absurd token counts can't panic.** Adding `TokenCounts` or `Usage`, as `Chat`
  and `Usage::billed` do, stops at `u64::MAX`. It panicked in debug builds and
  wrapped in release ones.
- **Rendering to Markdown or HTML can't panic on a block that has no JSON.** The
  reason is shown in its place.

Client:

- **`retry-after` is kept for every failed response.** Only rate limits and
  overloads had it, though the API documents it for a 503 too, and has it heeded
  whatever the status.
- **A failed response whose body is cut off keeps its status**, and so whether
  to retry it. It was a bare `Error::HTTP` that said not to. What came of the
  body is shown, and that the rest did not.
- **`Client::stream` no longer reads JSON or HTML as an empty stream.** A server
  that ignores `stream: true`, or a login page, gave no events and no error. An
  API error sent with a 200 is an `Error::Anthropic`, for `Client::message` too.
- **While a token endpoint hangs, requests go on with the token they have.**
  Each one in the last two minutes of a token's life waited for a renewal, and
  failed if its caller gave up first. A renewal that was given up now counts as
  a failed one, and the next try is ten seconds later.
- **`temperature` and `top_p` are sent with the digits they were set to**:
  `0.7`, not `0.699999988079071`.
- A token that ran out while the machine was suspended is renewed. If it had
  been fetched less than a minute before, its `401` was final.
- An identity token file with whitespace before a long token is no longer cut
  off at the end and sent: the whitespace doesn't count, and a token over 16 KiB
  is refused.
- `IdentityToken::file` takes paths with long dotted names, such as
  `claude-batch-worker.production-us-east-1.jwt`, which it wiped as if they were
  tokens.
- `Client::message` and `Client::stream` return an `Error::InvalidInput` for a
  prompt that is no JSON object, where they panicked.
- An endpoint set to a URL that can have no path (`data:x`) is an
  `Error::InvalidInput` where a path is to be added to it. It panicked.
- `Client::batch` and `Client::tagged_batch` don't send a prompt's `stream`,
  which the API refuses once the batch has ended.
- A serialized `Error::HTTP` says why a redirect was refused or a request could
  not be built, as its `Display` does.
- **`Error::is_retryable` is true for an answer that broke off.** It was not, so
  the poll loop in `batch::Error`'s docs gave up on a finished batch whose
  download was cut off. `credential::Error::is_retryable` stays false for one, as
  an exchange may have used up its identity token.
- An errored `BatchResult` is written with its `request_id` where the API has
  it, beside the inner error and not in it.

Streams:

- **`with_json` and `json_items` say when a tool call was cut off** at
  `max_tokens`, with `Error::JsonAssembly`, as documented. The API never closes
  such a call, and a list cut short ended as if it were whole.
- **A call is dropped if a piece of its input was lost** to an `Error::Parse` or
  `Error::Stream`, with an `Error::MessageAssembly` that names it. It was
  finished from what was left, which could be a call the model never made.
  `with_json` stops scanning such a block, and `with_message` refuses the deltas
  of a block whose start was lost, which it added to the block before.
- **A call cut off by a full context window stays in the assembled message**,
  closed and never dispatched, as one cut off at `max_tokens` does.
- **`with_json` yields a string, object or array at its closing byte**, as
  documented, not at the comma after it: the last element of a list cut off
  there was never yielded. A number or literal still waits for what follows.
- **`with_json` yields the elements before one that doesn't parse**, however the
  network split the text.
- **`with_json` and `json_items` scan a call that arrives whole** in its
  `content_block_start`, as one made by code execution does. Its list read as
  empty.
- **`Stream::record` no longer hangs on a writer that is full** (one that
  answers `Ok(0)`, such as a fixed-size buffer): the recording stops and the
  stream goes on.
- **`Stream::record` writes an event of several `data:` lines as one line**, so
  it replays. The newlines between them become tabs. Anthropic sends one line
  per event.
- **The cache breakdown of a streamed message is of its own total.** When a
  fallback model answered, `usage.cache_creation` was still that of the model
  that declined, and `Usage::billed` counted it twice. It now comes from the
  `iterations`, and is `None` if they don't add up to the total.
- **A clipped call with a million open brackets no longer hangs the stream.**
  Closing its input took time by the square of their number. JSON nested more
  than 128 deep is not read anyway, and is given up on at once.
- **What ends a stream is one error**, whichever way it is read. With
  `with_json` an `overloaded_error` in the middle of a list was followed by a
  `JsonAssembly` that suggested `max_tokens`. A connection that breaks inside a
  call or a list is one too: what was lost is said if the stream goes on.
- **A lost start is said once, and always.** When the start of a message's first
  block, or of the message, was lost, `with_message` gave an error for every
  delta. When that of a call was, `with_tool_use`, `with_message` and
  `with_json` gave none, and the message arrived with a `stop_reason` of
  `tool_use` and no such call.
- **`Delta::merge` no longer overflows on the server's token estimates.** Two
  huge ones panicked in a debug build, and made a small sum in any other.

Prompts and messages:

- **A prompt can no longer be saved that does not load again.** `serde_json`
  reads JSON up to 127 levels deep, and the input of a call can come almost as
  deep, before the prompt is around it. A turn with JSON nested more than 100
  deep is now refused with `TurnOrderError::TooDeep`, a stream event with
  `ApplyEventError::TooDeep`, and a streamed call is dropped, with an error.
- **`response::Message::json` reads the last text block**, as Anthropic says to,
  where it read the first. With a server tool that was the text written around
  the search, and after a fallback midway through a stream the unfinished JSON
  of the model that declined. What comes before a `Block::Fallback` is never
  read.
- **`Prompt::extend` and `handle_stream_event` take the reply to a waiting
  server tool.** They refused its `message_start` for lacking the results that
  come right after it. `message_stop` now looks for them.
- **`Prompt::cache` marks no deferred tool**, which the API answers with a 400,
  but the last one that isn't deferred. `check_cache`, and the placement methods
  that return a `Result`, refuse one marked by hand, with the new
  `CacheError::Deferred`.
- `Prompt::cache` falls back to `system`, then `tools`, when the only messages
  are ones that take no marker, such as `SystemMessage::effort`. It placed none.
- **A `#[serde(flatten)]`ed enum's schema can be satisfied.**
  `sanitize_for_anthropic` closed the struct and each branch of the enum, so
  that each refused the other's properties. The struct's now go into the
  branches. A tool's input still can't be such a struct itself, only hold one:
  the API takes no union at the top level.
- `sanitize_for_anthropic` adds `additionalProperties: false` to an optional
  struct with no fields too.
- **Markdown, HTML and `Display` keep the text before a hidden tool call** (or
  result). With the default options the whole message was left out.
- `Block::merge_deltas` keeps what an earlier call put into a thought when the
  signature comes in a later one, and refuses such a batch for a thought that is
  already signed.
- A `tool_result` without `content`, and `citations` without `enabled`, are read
  as the API reads them. Either failed the whole `Prompt`.
- **Two `#[serde(flatten)]`ed enums in one struct have a schema that can be
  satisfied**, too: one `anyOf` with a branch for each combination. They were an
  `allOf` of two unions, each closed to the other's properties, which the API
  refuses.
- **`sanitize_for_anthropic` no longer drops a `oneOf` beside an `anyOf`.** They
  are combined in the same way. Where that can't be done (a `$ref`, or more than
  1000 combinations), the `oneOf` goes into an `allOf`, which the API refuses, and
  says so.
- `Image::encode` can make a JPEG, with the `jpeg` feature. It was always an
  error, as a JPEG has no alpha channel: what is transparent is now shown on
  white.
- `Prompt::push_examples` leaves the output format alone when it fails.
- `MediaType::detect` goes by the extension, in upper or lower case: `IMG.JPG`
  is a JPEG, and `x.apng` is no PNG.
- `response::Message::thread` is `None` for an empty reply, which is not to be
  seated: the next request would have repeated the turn before it.

Tools:

- **`Chat` sends the container id back when a turn goes on.** Results of a
  programmatic tool call went out without it, which the API's docs say it
  refuses, and a paused turn lost the files it had made.
- The text editor's `max_characters` applies after `view_range`, so lines past
  the cap can be read, and a view it cuts says which lines are missing and how
  to read on. Before, such a range came back empty and no cut was mentioned.
- A memory or text editor command with a missing or malformed field is answered
  with what is wrong (`MemoryError::Malformed`, `EditorError::Malformed`), not
  as an unsupported command.
- An `insert` by the memory or text editor backend keeps the file's CRLF line
  endings, and adds no final newline to a file without one unless the text goes
  at its end.
- A memory `rename` can't give a file a name without an allowed extension, which
  hid it from every listing.
- `ToolBox::named` takes the names the API does: ASCII letters, digits, `_` and
  `-`, up to 128. It refused `box2`, and took `café`.
- A tool added to a `ToolBox` between two `Chat` runs is connected to the box's
  mailbox, so its notifications arrive.
- `MethodBuilder`'s `string_param` and the like add their parameter, and require
  it if asked to, when the `schema` it was given has no `properties` or
  `required`.
- `#[tool]` takes methods named by a raw identifier (`r#move`, offered as
  `move`), and those with a leading `_` or a `__` in their name, which were
  offered to the model and never found, can be called.

Bash sandbox (those of `bashd` need the `misan-bashd` image of this release):

- **bashd**: a foreground command that left a process holding its output hung
  until that process ended, past its timeout, and a disconnect no longer reached
  it. A timeout or a cancel now also sends SIGKILL to whatever is left of the
  process group after the grace period, where a child that ignored SIGTERM used
  to survive.
- **bashd**: `kill`, `restart` and a job's timeout reach a background job whose
  shell has exited while something it started still runs.
- **bashd**: `restart` also stops what an earlier command left running (`server
  &`), which ran on and kept its port, and answers once it is gone.
- **bashd**: `restart`, `kill` and timeouts reach what runs under `timeout`, or
  as a job of `set -m`, in a process group of its own. Each command runs in its
  own session now, started with the `setsid` program, which `bashd` needs on
  Linux (the image has it). What a command starts with `setsid` itself lives on.
- **bashd**: with `persist_cwd`, a command that `restart` stopped could set the
  working directory after the restart had reset it.
- **bashd**: a job's output that was saved and can't be read is reported. It was
  left out without a word.
- **bashd**, and `DockerSandbox::wait`: a timeout can have a fraction of a second.
  Half a second was sent as 0, and didn't wait at all.
- **bashd**: a `wait` with a timeout past what the clock can hold no longer
  panics.
- **bashd**: `poll` and `wait` no longer lose what a job writes just before it
  ends. `RichBash`'s completion note could miss the last lines.
- **bashd**: a character that falls across two reads is no longer replaced with
  U+FFFD.
- **bashd**: a command killed by a signal has the exit code 128 + signal (137
  when out of memory), where it had none and looked like a success.
- **bashd**: with `persist_cwd`, deleting the working directory no longer breaks
  every later command: the session goes back to the workdir and says so. A
  command that calls `exit` now carries its directory over too.
- **bashd**: a background job whose output could not be saved, as when `/tmp` is
  full, says so.
- `DockerSandbox`: an HTTP error from `bashd` (a command over its 2 MB limit), a
  response that ends early and a malformed event are errors, not empty
  successful results.
- `DockerSandbox`: a tmpfs home is the run user's, whoever that is. With
  `.user("bob").home_fs("tmpfs")` it was the `agent`'s, and bob couldn't enter
  it. A volume home is bob's too when `workdir` is elsewhere.
- `DockerSandbox`: a `poll` after a `kill` gives what is new, not all of the
  output again.
- `RichBash`'s `check_output` tells the model that it gets only what is new. It
  promised the output so far.
- `DockerSandbox`: a `setup` script may end in a newline or a comment.
- `DockerSandbox`: a sandbox started again after a teardown no longer skips the
  first output of its background jobs.
- `RichBash` sends the note it promises for a job still running at teardown, so
  a resumed conversation learns that the job was stopped.

Tools and `Chat`:

- A `str_replace` in the memory tool or the text editor, of a text found on
  every line of a long file, took time by the square of the file's length.
- `Chat`: a `track_usage` sink whose lock was poisoned by a panic elsewhere no
  longer makes the run panic and lose the response.

- The `memory` and `text-editor` features build again without their `-fs` ones.

Other formats, and the chat demo:

- HTML output escapes text, code, math and footnote names once: `a < b` no
  longer displays as `a &lt; b`.
- `openai`: a user turn's tool results go before its text, right after the calls
  they answer.
- `openai`: a prompt with only server tools no longer sends `"tools": []`, nor a
  tool choice.
- `openai`: a tool choice that names a tool that isn't converted, such as a
  server tool, is left out with it, also when other tools remain.
- `openai`: an assistant's turn of only thinking is left out. It became a message
  with neither content nor calls, which OpenAI refuses.
- `openai`: a tool call with no arguments has an empty object as its `input`,
  and one whose arguments are not JSON (cut off, say) keeps them as a string.
  Both were `null`.
- `dioxus`: `ToolUse::Show` shows the tool's name when `show_name` is set.
- Chat demo: messages and dropped prompts over 2 MB are accepted. A message that
  can't be sent says why and keeps its attachments, where the page used to lose
  them and show "Connecting" until reloaded.

Documentation:

- `Block::Text`, the README and the skill say what the `langsan` feature, which
  is now off by default, does: in requests and responses, everything from the
  first disallowed character of a text to the last becomes
  `[N BYTES SANITIZED]`. `\r` is one, so replace `\r\n` with `\n` first.
- `Client::batch_poll` says which errors are worth another poll: those that
  `Error::is_retryable` says are, not all but one.
- The bash docs and `RichBash`'s method descriptions say what persists between
  commands: files do, the environment doesn't, and the working directory only
  with `persist_cwd`.
- `Disposition`'s example loop stops on a `tool_use` without a call, as a failed
  compaction on demand can be, where it asked again, and goes on in the
  container the turn's code ran in.
- `Client::loopback` says what one of your own has to keep: no proxy, and
  `localhost` pinned to this machine. `Client::base_url` says why an access
  token can't go over plain `http` on a private network.
- `Container::expires_at` is no deadline: an idle container is restored by its
  id for 30 days, and a programmatic call waits about 4 minutes.
- `with_json` and `json_items` say that elements repeat after a fallback midway
  through a stream. With `eager_input_streaming`, a number at the very end of a
  call cut off at `max_tokens` may be the first digits of a longer one.
- `Fallback::output_config` says that one of its fields alone can't be cleared.
- `openai` says that anything but text in a tool result is left out, and
  `skills::Files::from_dir` that an empty directory is.
- The README says what a `wasm32-unknown-unknown` build needs: `uuid` with a
  source of randomness.

## [1.0.0-alpha.36] — 2026-12-29

The crate reads Server-Sent Events itself, in place of `eventsource-stream`.
Requests are sent byte for byte as in the section below.

### Security

- **A stream that starts with a byte order mark no longer panics.**
  `eventsource-stream` 0.2.3 does (RUSTSEC-2026-0733), and has no fixed
  release. It is no longer a dependency.
- **A tool call's index can no longer fill the memory.**
  `openai::ChatStreamAccumulator` made a list as long as the largest index
  the server sent, up to 2³². Indexes that are skipped no longer make empty
  tool calls, either.
- Fuzz targets for a streamed reply, from bytes to assembled message: `just
  fuzz`.

### Breaking

- **`stream::Error::Stream` holds a `reqwest::Error`**, where it held an
  `eventsource_stream::EventStreamError` around one. Its message loses the
  inner "Transport error: ". The `Utf8` and `Parser` cases are gone: invalid
  UTF-8 is replaced with U+FFFD, as the format says, where it held the stream
  up and failed it at its end.
- **`stream::Error::Parse` and `stream::Error::Anthropic` hold an
  `sse::Event`**, with the same fields as the `eventsource_stream::Event` it
  replaces, except that `id` is an `Arc<str>`. `Stream::new` takes a stream of
  `Result<sse::Event, reqwest::Error>`, as `sse::events` makes.
- **`exports::eventsource_stream` is removed.** In place of
  `bytes.eventsource()`, call `misanthropic::sse::events(bytes)`.

### Added

- **`sse`**: `sse::events` for a stream of byte chunks, `sse::Parser` for
  chunks pushed by hand, and `sse::Event`. In every build, with no feature.

### Fixed

- An event whose blank line ends in `\r` is delivered at once. It used to wait
  for the next byte.
- A `retry:` with a sign (`+5`) is ignored: the format takes digits only.

## [1.0.0-alpha.35] — 2026-12-24

`reqwest` 0.13, from 0.12. Every request is sent byte for byte as before,
headers and all, over HTTP/1.1 and HTTP/2. What differs is the TLS handshake:
it now offers a post-quantum key exchange (`X25519MLKEM768`) first, which makes
its first message about 1.2 kB longer.

### Breaking

- **`exports::reqwest` is 0.13**, and so are `Client::inner`,
  `Client::loopback`, the `RequestBuilder` and `Response` that `request_raw` and
  the like return, and the error in `Error::HTTP`. A `reqwest::Client` of your
  own has to be one of 0.13: `tls_certs_only` replaces
  `tls_built_in_root_certs(false)`, and `RequestBuilder::query` and `form` need
  `reqwest`'s `query` and `form` features, which this crate doesn't turn on. See
  [its changelog](https://github.com/seanmonstar/reqwest/blob/master/CHANGELOG.md).
- **A client you build yourself trusts the platform's certificates**, not
  compiled-in ones, and building it fails where there are none, as in a `FROM
  scratch` container. `Client::inner`'s docs show how to keep the roots this
  crate uses.
- **One root is no longer trusted**: Turkey's government CA (`TUBITAK Kamu SM
  SSL Kok Sertifikasi - Surum 1`). Mozilla trusts it for `.tr` names only,
  which `reqwest` 0.13 can't be told, so the choice was every name or none. Only
  a gateway with a certificate from it is affected, and needs an `inner` of its
  own.
- **The TLS backend is `rustls` with `aws-lc-rs`**, where it was `rustls` with
  `ring`. If your program uses `rustls` itself with the `ring` feature, both are
  now built in, and `rustls`'s own `ClientConfig::builder()` and
  `ServerConfig::builder()` panic until you choose one with
  `CryptoProvider::install_default`. This crate's clients use the one you
  install, or `aws-lc-rs`.
- **Without the `rustls-tls` feature**, TLS from another crate's `reqwest` 0.13
  trusts the platform's certificates, and `Client::new` and the other
  constructors panic where there are none. A crate still on 0.12 no longer
  brings TLS to this one.

### Changed

- **Mozilla's root certificates are still compiled in** with `rustls-tls`, which
  is on by default, though `reqwest` 0.13 would use the platform's: a static
  binary needs no certificate store. They now come from `webpki-root-certs`, in
  place of `webpki-roots`. This holds for `Client::inner`, `Client::loopback`
  and the client a `Federation` makes its exchanges with. They are as old as
  your lock file, so run `cargo update` now and then.
- **Building needs a C compiler for the target**, as it did for `ring`, but
  `aws-lc-rs` compiles more. For musl that is `musl-tools` on Debian, or
  `build-base` and `linux-headers` on Alpine. Windows needs no NASM.
- `reqwest` 0.13 needs Rust 1.85, as this crate's edition already did.
- The `bash-container` feature generates its certificates with `aws-lc-rs` too.

### Added

- The `https_get` example makes one HTTPS request with the client's own TLS and
  no API key, to check that a binary works where it will run.

## [1.0.0-alpha.34] — 2026-12-24

A request that a client with an API key makes, and that uses none of what is
new here, is sent byte for byte as before, headers and all.

### Security

- **An answer that quotes the credential doesn't get it into an error or the
  log.** A proxy that shows what it was sent did, for an API key as for a
  token. A text of a response that has 8 characters in a row of it, but for its
  public start (`sk-ant-api03-`), is now `[left out: it quotes the
  credential]`: the message, type, details and ids of an API error, a body that
  is no JSON or not what it should be, the errors of a stream, and every line
  that logs a response. What `Stream::record` writes is as it was received.
- **`Client::batch_poll` never sends the credential to another host.** It
  fetched the results from whatever URL the answer gave. Now that only says
  that they are there, and they come from `Client::batch_url`, by the batch's
  id. So they do behind a gateway too.
- **An access token is never sent over plain `http`**, but to a loopback host:
  `Error::InsecureUrl`. Nor to a URL with a user name or a password, which go
  in the same header: `Error::UrlLogin`. API keys are sent as before, so use
  `https` for a real one.
- **Requests to a loopback host over plain `http` ignore the system's proxy
  settings**, as a proxy would see the credential and the prompt.
- **The debug log leaves out the user name and password of a URL.**

### Breaking

- **`Client::key` is now `Client::credential`**, a `Credential`, which can be
  one that is renewed. `client.key = key.into()` becomes
  `client.credential = key.into()`, and `client.key.read()` becomes
  `client.credential.key().await?.read()`.
- **`Client::request_raw` is async and returns a `Result`**, as a token may
  have to be fetched. **`get_raw` and `post_raw` return the crate's
  `client::Result`**, not `reqwest`'s.
- **`Client` has a new public field, `loopback`**: the `reqwest::Client` for
  plain `http` to this machine. What you set on an `inner` of your own, like a
  timeout, does not apply there.

### Added

- **[Workload Identity Federation](https://platform.claude.com/docs/en/manage-claude/workload-identity-federation)**:
  `Client::from_credential(Federation::new(rule, organization, identity))`
  exchanges a token of your identity provider for a short-lived access token,
  with no API key. `IdentityToken::file` is read again for every exchange;
  `IdentityToken::from_fn` asks a provider. The exchange is only made over
  `https`, or to a loopback host, follows no redirect, and has 30 seconds. No
  error or log has any text of the token endpoint's in it. See the
  `federation` module and the `federation_check` example.
- **`credential::Source`**, for access tokens from anywhere else. Tokens are
  shared by a client's clones, fetched once however many requests wait, and
  renewed before they run out.
- **A request whose token is refused (`401`) is sent once more with a new
  one**, but not one that creates a batch, a file or a skill, or that has MCP
  servers, nor `Client::post`: `ErrorInfo::token_replaced` says that the next
  request has a new token. This is only for a credential that can be renewed.
- **`client::Error::Credential`**, with a `credential::Error` that says why
  there is no token; and **`Error::TokenRefused`**, for a token that the API
  refused and that could not be replaced. `is_retryable` knows both.

### Fixed

- A response header that can't be read is no longer quoted in the log, nor is
  the type of an unknown delta or the id of an unknown batch result: the
  message or the batch has them.

## [1.0.0-alpha.33] — 2026-12-24

A prompt that uses none of what is new here is sent byte for byte as before,
**but for where some cache markers go**: an assistant turn whose last block is a
server tool's result is now marked there, where it got no marker, and a turn
that went on after a marked pause (or any message marked only before its end)
is now marked at its end too by `cache_windowed` and `Chat::cache`.

### Security

- **The debug log no longer shows fallback credit and resumption tokens**, and
  the Markdown settings of a prompt leave them out. One redactor now covers
  every line that logs a request or a response, the parse failures and the
  non-JSON errors too: those tokens, an MCP server's token and URL, and the
  names a token endpoint uses (`access_token`, `assertion`).
### Breaking

- **`FilterExt::text` and `deltas` pass errors through.** They dropped every
  error item, so a stream the API cut short read as a complete text. So
  `stream.text().try_collect::<String>()` can now fail, and discards the text
  so far: read the items one by one to keep it.
- **A content block of a `type` this crate doesn't know deserializes**, as a
  `Block::Other`, where it failed the message. So does an unknown stream event
  (`Event::Other`) or delta (`Delta::Other`), which were error items. A known
  type with something wrong in it is still an error, and says what is wrong,
  now through a whole `Content` or a stream too. An unknown block in an MCP
  server's result is one too, where the whole result was an
  `McpToolResultContent::Other`.
- **`Prompt::max_tokens` is a `u32`** (was `NonZeroU32`), as are the arguments
  of the builder and of `CachedPrompt::set_max_tokens`, and
  `Fallback::max_tokens` with its builder. Drop the
  `NonZeroU32::new(..).unwrap()`, or add `.get()`. Zero is a cache pre-warm,
  so guard against it where you compute the value.
- **`Chat` stops with the new `Stop::UnknownContent`** at a turn that calls
  tools and holds a block this crate doesn't know, which may be one more call:
  nothing is run or seated. It stops with the new `Stop::Prewarm` at the answer
  to a pre-warm. A `tool_use` turn with no call to answer is `Stop::Unusable`,
  where the run ended as if the assistant were done.
- **`batch::Id` is any id the API takes**, not only a UUID, and is compared as
  a string. `Uuid` still converts into it, but `Uuid::from(id)` is now
  `id.uuid()`, an `Option`. Parsing one, and `Prompts::try_get`, fail with
  `batch::IdError`. An upper-case or unhyphenated spelling of a UUID no longer
  finds the prompt: parse it as a `Uuid` for `Prompts::get_id`.
- **`Client::tagged_batch` refuses an id given twice** (`Error::BatchId`)
  where it kept the last prompt.
- **A cache marker can move**, as said above: for a turn that pauses on a
  server tool's result, to that result, and to its real end once it goes on.
  **`Block`'s server tool results, the advisor's among them, and
  `ToolReference` have a `cache_control` field**, so a pattern needs `..` and a
  literal the field.
- **An empty `max_tokens` response with no output tokens is
  `Disposition::Done`**, where it was `Clipped`: it answers a pre-warm. Check
  `Message::is_prewarm`.
- **`stream::Delta::Thought` has an `estimated_tokens` field and is
  `#[non_exhaustive]`**: match with `..`, build with `Delta::thought`,
  `with_signature` and `with_estimated_tokens`.
- **`Block::Compaction`'s `tool_changes` is an `Option<Vec<ToolChange>>`** (was
  raw JSON).
- **`ErrorCode`s that were `Other("…")` are variants** where the crate now
  knows them. Match on the variant, or compare `name()`.
- **`AnthropicError::status` is the response's own status** where it isn't the
  usual one of the error's kind, e.g. 503 for an `api_error`, or 402 for a
  `billing_error` that had none. Serialized, such an error has a `code`.
- **`Prompt`, `CustomMethodDef`, `response::Message`, `markdown::Options` and
  `dioxus::Options` have new public fields** (`fallback_credit_token`,
  `input_examples`, `unknown_deltas`, and `unknown` for both `Options`). A
  struct literal without `..` needs them.
- `CacheError::Nested` is for documents too, and its message is reworded.

### Added

- **Forward compatibility.** `Block::Other`, `Event::Other` and `Delta::Other`
  keep what the API adds after this release, as it came: a paid response or
  batch result is no longer lost to one, and a conversation holding one can be
  sent back. An unknown block is never run as a tool call, and automatic cache
  placement passes over it.
- **`has_unknown()`**, on `response::Message`, `Block`, `Content` and `Prompt`,
  says whether anything was kept without being understood: an unknown block or
  delta, the unmodeled content of a server tool's or an MCP server's result, a
  citation, a caller, a change of tools, a stop reason. **`deny_unknown()`**,
  on `response::Message` and `FilterExt`, refuses it, by name.
  `Chat::deny_unknown()` stops at any such response.
- **Cache pre-warming**: `Prompt::prewarm`, which returns a `Result`: a
  `PrewarmError` for a prompt that would warm nothing or can't be warmed, as
  while a call has no result. A `running` result is one: a pre-warm keeps the
  cache through a long async call. `response::Message::is_prewarm`.
- **Batch ids of your own**: `client.tagged_batch([("order_42", prompt)])`,
  `Prompts::tagged`. `Client::batch_results` reads a batch that another tool
  submitted.
- **Tools offered, defined and withdrawn mid-conversation**, without losing the
  prompt cache: `SystemMessage::add_tool` and `remove_tool`
  (`Beta::InlineTools`), an MCP server's `McpToolset` too.
- **`is_retryable`** on `client::Error`, `AnthropicError` and `ErrorCode`. It
  goes by what the API says of the response (`should_retry`), then by the
  error's code, then by its status: a 429 for a spend cap is not retryable, a
  failed connection is.
- **The documented error codes as `ErrorCode` variants.**
- **Tool use examples**: `MethodBuilder::input_examples`.
- **Fallback credit**: `Prompt::fallback_credit_token` and
  `Usage::fallback_credit` (`Beta::FallbackCredit`).
- **`Delta::estimated_tokens`**: progress while the model thinks
  (`Beta::ThinkingTokenCount`).
- `TurnOrderError::Unassembled`: an unknown block that was streamed in pieces
  can be saved, but a `Prompt` refuses it, naming it, as the API would.
- `response::Message::unknown_deltas`: streamed deltas this crate doesn't know,
  for blocks it does. One for a tool call, whoever runs it, is an error item
  too, and the call is not in the message, as its input can't be known.
- `markdown::Options::unknown` (on in `verbose()` and `transcript()`) and
  `dioxus::Options::unknown` name an unknown block where there is one.
- `cache_control` on a custom-content document's chunks, where it is the
  document's, and on a search result's text, where the API ignores it; and a
  chunk image's `transformations`.
- **`Beta`** variants `InlineTools`, `MidConversationToolChanges`,
  `FallbackCredit`, `FallbackCredit20260601`, `ServerSideFallback20260601`,
  `ThinkingTokenCount` and `Output300k`.
- `ServerMethodDef::{ToolSearchRegexLatest, ToolSearchBm25Latest}`, for a
  definition with the undated `type`, which used not to parse.
- `ServerToolUsage::code_execution_requests`. `CacheControl` and `CacheTtl` are
  always `PartialEq`.

### Fixed

- **`usage.input_tokens: null` on a `message_delta`** failed the event, and with
  it the stop reason. It leaves the count from `message_start` in place; see
  `TokenCounts::input_tokens_reported`.
- **A turn that went on after a pause was not cached to its end** if the pause
  had been marked: `cache_windowed` and `Chat::cache` took the marker inside it
  for one at its end.
- A streamed delta that is no input for the open tool call was applied to the
  block before the call. It is an error, and drops the call.
- `Content::drop_declined` leaves out `connector_text`, as the API asks.
- Importing a tool definition dropped its `input_examples`, and failed without
  a `description`.
- A token estimate for a `redacted_thinking` block no longer makes a stream
  yield an error.
- The client copies a response body for the log only when debug logging is on.

## [1.0.0-alpha.32] — 2026-12-24

A prompt that uses none of what is new here is sent byte for byte as before.

### Security

- **The API key no longer follows a redirect to another host.** `reqwest`
  strips `Authorization` when a redirect changes host, but not `x-api-key`, so
  a misbehaving gateway could pass the key on. The client this crate builds
  refuses any redirect that leaves the scheme, host and port of the request,
  with an error that names both. If you set `Client::inner` yourself, give
  that client a redirect policy that does the same.

### Breaking

- **`tool::Use` and `tool::Result` are `#[non_exhaustive]`** and have a
  `toolset_name` field. Build them with `Use::new` and `Result::new`, or
  answer a call with the new `Use::result`.
- **`tool::Result::is_error` is a method**, `is_error()`: the API refuses
  `is_error` beside the new `status`, so neither is a field. Set it with
  `error()`.
- **`Chat` keeps the tools the API runs on a seeded prompt**, as
  `ToolBox::prepare` now does: web search, an MCP toolset and the like, and
  `Wait`. They used to be dropped without a word. Client tools are replaced by
  the box's, as before. A tool that both define, differently, is an error
  (`Stop::Tool`).
- **`Client::count_tokens` returns a `response::TokenCount`**, not a `u32`. It
  derefs to the number, displays as it, and compares with a `u32` or another
  count. Write `*count` (or `u32::from(count)`) in arithmetic (`*count + 1`),
  a cast (`*count as f64`), a call or a `let` that wants a `u32`, a comparison
  with another integer type, and `(*count).max(1)`. It keeps the
  `original_input_tokens` that used to be dropped.
- **`key::InvalidKeyLength` is now the enum `key::InvalidKey`**, with the old
  one as `InvalidKey::Length`. `Client::new` also refuses an access token
  (`sk-ant-oat…`), which it sent in the wrong header, and a key with a control
  character, which panicked at the first request.
- **`ErrorInfo::request_id` is in `ErrorInfo::meta`**, a `response::Meta`.
  `AnthropicError::request_id()` is as it was.
- **`Mailbox::send` takes a third argument, `completes`**: the id of the call
  whose background work the push reports, or `None` for a reminder or a tool
  that is only subscribed to. **`Notification`** has the matching field, and is
  `#[non_exhaustive]`: `Notification::new` builds one.
- **`ErasedMethod::dispatch` takes the `Use`**, not its input, and returns
  `Result<Content, Content>`, not `(Content, bool)`. `Method` is unchanged.
- **`InferenceGeo::Eu` is gone**: the API answers it with a 400 ("must be one
  of ['global', 'us']"). `Global`, the default, and `Custom` are new, and the
  enum is no longer `Copy`.
- **`Memory`, `TextEditor` and `Bash` are `#[non_exhaustive]` and built with
  setters**, like the server tool configs: `TextEditor { max_characters:
  Some(9), ..Default::default() }` becomes
  `TextEditor::latest().max_characters(9)`. Each carries a `version`, which is
  the wire `type`: serialized on its own, a config now includes it.
- **`prompt::Skill::id` is a `SkillId` and `version` an
  `Option<SkillVersionId>`**, where both were strings. Strings convert with
  `.into()`, and `as_str` reads one.
- **An id that would name another endpoint is refused before it is sent**, with
  the new `client::Error::InvalidInput`: an empty one, `.`, `..`, or one with a
  control character. `delete_file("")` used to go to the list's URL. This
  covers files, batches and models. The file name of an upload may not have a
  control character either.
- **Turn order refuses a misplaced result for an async call**: two with no
  assistant turn between them (`TurnOrderError::RepeatedToolResult`), one after
  the result that ended it (`ToolResultAfterEnd`), or a running one for a
  toolset's call (`RunningToolsetCall`). Conversations with no running result
  are checked as before.
- **`ApplyEventError::UnexpectedMessage` is gone**: nothing makes it any more
  (see Fixed).
- `tool::ServerMethodDef::name` returns a `&str` borrowed from `self`, not a
  `&'static str`: an `McpToolset`'s is its server's name.
- `Client::MODELS_URL` has no `?limit=1000`, and `Client::model` keeps the
  query string of a custom `models_url`, which it used to drop.
- `files::Page` and `files::Query` are aliases of the new
  `page::TokenPage<File>` and `page::TokenQuery`. They are used as before; the
  page's JSON Schema is named `TokenPage_for_File`.
- `Prompt` has new public fields, `mcp_servers` and `billing_policy`, and
  `Client` has `workspace_id`, `user_profile_id` and `skills_url`. A struct
  literal without `..` needs them.

### Added

- **The [MCP connector](https://platform.claude.com/docs/en/agents-and-tools/mcp-connector)**:
  remote MCP servers the API connects to and calls itself.
  `Prompt::add_mcp_server(McpServer::new(name, url))` with an `McpToolset`
  (`allow`, `deny`, `defer_loading`, `configure`, `pin`, `cache`), and
  `Beta::McpClient20261121`, `McpClient20260915` or `McpClient20251120`. The
  calls are `Block::McpToolUse`, `McpToolResult` (text and images) and
  `McpToolListing`, and `stream::Event::McpToolUse`; `Chat` and `tool_uses`
  leave them to the API. See the `mcp_connector` example.
- **`key::Token`**, an MCP server's OAuth token: zeroized on drop, and redacted
  in `Debug`, the client's log and a rendered prompt. **A serialized `Prompt`
  holds it in the clear**: `Prompt::forget_mcp_tokens` drops it before saving.
- **Computer use** (`computer` feature): `ComputerToolset`
  (`computer_toolset_20260801`, no beta flag), the older `Computer`
  (`computer_20251124` / `computer_20250124`, with `Beta::ComputerUse20251124`
  / `Beta::ComputerUse20250124`), and `tool::computer::Command`, read from
  either's calls with `TryFrom<&Use>`. Bring your own screen, mouse and
  keyboard. (#28)
- **Browser use** (`browser` feature): `BrowserToolset`
  (`browser_toolset_20260801`, no beta flag), `tool::browser::Command`, and
  `Block::BrowserState` to report tabs and downloads.
- **Toolset batches**: `ToolBox` routes a toolset's calls by `toolset_name`,
  and `Chat` stops a toolset's batch at its first failed call. `Use::result`
  answers a call with its id and toolset; `Use::failed` and `Use::not_executed`
  are for one that failed and the ones after it.
- **The advisor tool**: `tool::Advisor` (needs `Beta::AdvisorTool`) lets the
  model consult a more capable one mid-turn. Its advice is a
  `Block::AdvisorToolResult`, in the open or encrypted. See the `advisor`
  example.
- **Types for [async tools](https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tools)**:
  `tool::Result::{running, completed, failed, status, is_running}`,
  `tool::Status`, the `tool::Wait` tool (`Wait::is_call`) and
  `tool::WaitInput`. The caller owns the loop, the running calls and the
  timeouts; `Chat` tracks none of them. See `Capabilities::async_tools` for the
  models.
- **`#[call_id]`** on a `#[method]` parameter passes it the call's id.
  `RichBash` uses it to name the `run` call in its completion notifications.
  `ToolArgs::from_input` reads a call's arguments, with an error the model can
  act on.
- **The [Skills API](https://platform.claude.com/docs/en/build-with-claude/skills-guide)**,
  in the new `skills` module: `Client::create_skill`, `skills` and
  `skills_from` (streams that fetch pages as they are read), `skills_page`,
  `skill` and `delete_skill`; `create_skill_version`, `skill_versions`,
  `skill_versions_page`, `skill_version`, `download_skill_version` and
  `delete_skill_version`. `Prompt::container` takes the `SkillInfo` that comes
  back, and `Skill::custom(&skill).version(&version)` pins a version. No beta
  flag is needed.
- **`skills::Files`**, what a skill is uploaded from: `Files::from_dir`, or
  `(path, data)` pairs. **`from_dir` refuses a hidden file or directory**
  (`.env`, `.git`), a symbolic link, or more than 30 MB, with an error that
  names the path, rather than upload it or leave it out; add a hidden file the
  skill needs with `Files::file`.
- **`SkillSource::AnthropicExample` and `Plugin`**, which the skill list may
  report, and `SkillSource::name`.
- **The metadata of a response**: `Message::meta`, `Stream::meta`,
  `TokenCount::meta` and `AnthropicError::meta` give a `response::Meta` with
  the `request_id`, the organization and workspace, and the `RateLimits` left
  (requests, tokens, fast mode, Priority Tier), each with its `limit`,
  `remaining` and `reset`. It is not serialized or compared, but for an error's
  request id. `mock::Reply::meta` scripts it.
- **`AnthropicError::should_retry`**: what the API says of retrying, from
  `x-should-retry`.
- **`Client::bearer` and `Key::bearer`**, for access tokens
  (`sk-ant-oat01-…`), sent as `Authorization: Bearer`. Tokens are not renewed.
- **`Client::workspace_id`**, which a key scoped to the organization needs,
  and **`Client::user_profile_id`**, to attribute requests to an end customer.
  **`Prompt::billing_policy`** (`BillingPolicy`, `BillTo`) bills that customer,
  and needs the new `Beta::UserProfilesBilling`.
- **`Client::models_page`** and `model::Query`, with a `lifecycle` filter: the
  way to list retired models. `Lifecycle::name`.
- **`ModelInfo::allowed_fallback_models` and `Capabilities::compaction`**,
  which the API sends under `Beta::ServerSideFallback` and
  `Beta::CompactOnDemand`.
- **Every documented parameter of the client tools**: `allowed_callers`,
  `defer_loading`, `strict` and `input_examples` (of the tool's own typed
  `Command`) on `Memory`, `TextEditor` and `Bash`, and a `version` that also
  takes one this crate doesn't know (`MemoryVersion`, `TextEditorVersion`,
  `BashVersion`). The defaults send what they sent before, so a cached prefix
  survives the upgrade.
- **`timestamp::parse` and `timestamp::format`**, RFC 3339 to and from
  `SystemTime`.
- `Prompt::unfinished_server_tool_uses`: the server tool calls the API must run
  before anything else is said.
- `Block::server_side_use`, `Content::mcp_tool_listings`,
  `ServerMethodDef::is_client_side`, `IncompleteBlock::McpToolUse`, and `Hash`
  for `StopReason`.

### Fixed

- **A server tool called beside a client one no longer ends a `Chat`.** The API
  leaves the server's call waiting, takes a user turn of the `tool_result`s
  alone, and opens the next turn with the server tool's result. Turn order
  refused that user turn, so `Chat` ran the client tools and then lost their
  results. (Any other turn there is still an `UnfinishedServerToolUse`, whose
  message now says so.)
- **Adjacent tool calls streamed onto a prompt are all kept.** After
  `FilterExt::with_tool_use`, `Prompt::handle_stream_event` took the second for
  a contradiction, and it was lost.
- **`Client::models` follows `has_more`**, where it stopped at one page.
- **`Client::models`, `batches` and `files` end with an error** when the API
  names the page just fetched as the next one, which `batches` and `files`
  asked for forever, or says there is more without saying where, which left
  the list short.
- **A model name with a quote, a backslash or a control character** made
  `Model::from` panic, and an escape in one was read as JSON's.
- **`RichBash` says when a background job was killed or can't be watched any
  more**, as it does when one finishes.
- **`Client::count_tokens` counts a new message thread's prompt**, leaving out
  the `thread` the endpoint rejects. A thread's continuation, which is not the
  whole conversation, is an `InvalidInput`.
- A `#[method]` with parameters `#[tool]` can't use is reported at the
  parameter.
- The client copies a request body for the log only when debug logging is on.
- Formatting a time that no date can hold is an error, not a panic.
- **`batch` without `log` passes clippy**, and the crate and its examples are
  checked with the default features too.

## [1.0.0-alpha.31] — 2026-12-23

**Most of what is new here is in beta**: each feature names the `Beta` flag
it needs, which the client sends only when asked (`Client::beta`). A prompt
that uses none of it is sent byte for byte as before.

### Breaking

- **`response::Disposition` has a new case, `Compaction`**, for a response
  that is a summary rather than a turn (or a pause that failed to write one).
  The enum is exhaustive on purpose, so every `match` needs it: never seat
  such a response and resend. `Chat` stops with the new `Stop::Compaction`.
- **`Prompt::seat` takes `&mut Vec<SystemMessage>`** where it took
  `&mut Option<SystemMessage>`, and `chat::Parts::pending` and
  `chat::Error::pending` are that `Vec`: notes that last differently, or set
  the effort, can't be merged into one. Pass `&mut vec![]` for `&mut None`.
- **`RoleMessage` (`Message`, `UserMessage`, …) is `#[non_exhaustive]`**, with
  two new fields, `clear_at` and `output_config`. Replace
  `Message { role, content }` with `Message::new(role, content)` or
  `Message::from((role, content))`.
- **Every `AnthropicError` variant has an `info: Box<ErrorInfo>` field**
  (request id, error details). Match with `..`; build one with
  `AnthropicError::new(kind, message)` or `info: Default::default()`.
- **An error from the API carries its `request_id`, so `==` against one built
  by hand is false.** Compare the variant, `kind`, `message` or `error_code`.
- **`Content::tool_uses` (and `Message::tool_uses`) skips the calls of a
  model that declined**, those before a `Block::Fallback`: they are never to
  be run or answered.
- **`Chat::track_usage` adds `Usage::billed`**, not the top-level counts. The
  two are the same unless the request compacted, fell back to another model
  or ran the advisor, whose tokens the top-level counts leave out.
- **`StopReason::ServerTimeout` and `Compaction` are variants** where they
  were `Other("server_timeout")` and `Other("compaction")`. They are
  `Disposition::Clipped`, and `Paused` or `Compaction`.
- **`StopDetails::kind` is an `Option<StopReason>`**, and `StopDetailsKind` is
  gone: every stop of a resumable request has details, not only a refusal.
  **`StopDetails::category` is an `Option<RefusalCategory>`** (was a string),
  and `mock::Reply::refusal` takes one; a string still converts.
- **`AnthropicError::Unknown`'s `message` no longer starts with the error's
  `type`**, which is in `AnthropicError::kind`. `Display` still shows it,
  except for the type `unknown`. The error serializes under its own `type`,
  not `"unknown"`.
- **`retry_after` in `AnthropicError::{RateLimit, Overloaded}` and
  `mock::http_error` is an `Option<u32>`** (was `u64`).
- **`stream::Event::{ContentBlockDelta, ContentBlockStop, MessageDelta}` have
  new fields and are `#[non_exhaustive]`**, so that the next one won't
  break: match with `..`, and build with `Event::content_block_delta`,
  `content_block_stop` and `message_delta`.
- **`Thinking::Adaptive` and `Thinking::Enabled` are `#[non_exhaustive]`** and
  gained `block_binding`. Set the display with `Thinking::display`.
- **`DocumentSource::Content` holds a `DocumentContent`** where it held the
  chunks: they are `DocumentContent::Chunks`, beside a `Text` string form.
  `DocumentSource::from_content` takes a string, or a `Vec` or an array of
  chunks; `collect` another iterator into a `DocumentContent` first.
- **`Block::Image` has a `transformations` field**, `None` for the defaults.
  `Image` still converts into a `Block` by itself.
- **Consecutive system messages are legal turn order**, as they now are on the
  wire, and an assistant turn holding a `Block::Compaction` may open a
  conversation. `Prompt::seat` still merges alike notes.
- **`Prompt` and `markdown::Options` have new public fields.** A struct
  literal without `..` needs them.

### Added

- **Server-side fallback** (`Beta::ServerSideFallback`):
  `Prompt::fallbacks` lets other models answer when the requested one
  refuses. `Message::used_fallback` says whether one did, `Block::Fallback`
  where it took over, and `Content::drop_declined` (which `Prompt::seat`
  applies) takes out what the API won't have back from the model that
  declined.
- **Resumable Messages** (`Beta::Resumption`): with `Prompt::resumable`, a
  turn cut off by `max_tokens`, the server's timeout
  (`Prompt::server_timeout_minutes`) or a long server tool goes on from where
  it stopped: see `Prompt::resume`, `Message::resumption_token` and
  `Message::incomplete_content`. `Chat` resumes a paused turn by itself, and
  stops with `Stop::NoResumptionToken` if it can't.
- **Context editing** (#127, `Beta::ContextManagement`):
  `Prompt::context_management` with the `ClearToolUses` and `ClearThinking`
  edits, and `response::Message::context_management` for what they cleared.
- **Compaction**, at a token threshold (the `Compact` edit,
  `Beta::CompactThreshold`) or on demand (`Prompt::compaction`,
  `Beta::CompactOnDemand`): the API's summary in place of the history, as a
  `Block::Compaction`. See `Content::compaction_summary` and the `compaction`
  example. Rendered Markdown hides it unless `markdown::Options::compaction`
  is set.
- **Message threads** (`Beta::MessageThreads`): the API keeps a conversation
  for about five minutes, so a request sends only its new messages.
  `Prompt::on_thread` makes that request from the full conversation, given
  the last reply's `ThreadId` (`response::Message::thread`), or starts a new
  thread given `None`; `Error::thread_lost` says when to replay. See the
  `message_threads` example, and `prompt::Thread` for what a thread fixes and
  what it cannot be combined with.
- **System messages for one turn**: `SystemMessage::clear_at` with
  `ClearAt::NextUserMessage` (`Beta::MidConversationSystemClearAt`). Cache
  placement passes over them, and one marked by hand is
  `CacheError::TurnScoped`.
- **Effort per message**: `SystemMessage::effort` and `with_effort`
  (`Beta::MidConversationOutputConfig`), which keep the cache that changing
  `Prompt::effort` loses. An effort-only message may stand anywhere.
- **Task budgets**: `Prompt::task_budget` and `TaskBudget`
  (`Beta::TaskBudgets`).
- **`ThinkingDisplay::Updates` and `Titles`** (`Beta::ThinkingDisplayUpdates`,
  `Beta::ThinkingDisplayTitles`), and the `Thinking::display` setter.
- **Preserved-thinking controls** (`Beta::ThinkingBindingControls`):
  `Thinking::block_binding` on the request, and
  `Message::input_transformations` on the response, streamed or not.
- **`AnthropicError::request_id`** (quote it to Anthropic's support),
  **`error_code`** (`client::ErrorCode`, one cause of the error, typed for
  message threads), `kind`, `message` and `info`; `AnthropicError::new`; and
  `AnthropicError::Conflict` (409).
- **`Usage::billed`** and **`Usage::iterations`** (`response::Iteration`): what
  each step or model of a request used. To price a request that more than one
  model ran, go by the iterations.
- **The rest of `StopDetails`**: `RefusalCategory`, `recommended_model`,
  `fallback_credit_token` (its `Debug` hides the token),
  `fallback_has_prefill_claim` and `resumption`.
- **`Block::image_with`** and `ImageTransformations`: have the API refuse an
  oversized image (`OversizedImage::Error`) instead of scaling it down.
- Constructors for the new payloads, for tests, mocks and providers
  (`Iteration::new`, `Block::fallback`, `IncompleteBlock::text`, …), and
  `response::Builder` and `StopDetails` setters. `RoleMessage::new`.
- `Prompt`'s `Debug` shows `cache_control`, which it left out.

### Fixed

- **API errors kept neither the request id nor `details`** (the error code and
  what comes with it), also mid-stream and in batch results.
- **An error of unknown kind reports the HTTP status**, not a `code` that a
  compatible server put in its body, so retry logic isn't misled. A synthetic
  one (an expired or canceled batch item) reads back from JSON equal.
- **A streamed turn's final zero counts are kept** when the usage comes with
  `iterations`: a turn that is only a compaction reports no top-level tokens,
  as its non-streaming twin does.
- **A custom-content document whose `content` is a bare string now
  deserializes**, and is sent back as a string.
- `Client::count_tokens` leaves out `fallbacks` and
  `server_timeout_minutes`, which the endpoint rejects.

## [1.0.0-alpha.30] — 2026-12-23

**The default API version is `2023-06-01`, and a later release may change
it.** Pin the one you depend on with `Client::api_version`.

### Breaking

- **The client asks for API version `2023-06-01` by default again** (alpha.28
  and alpha.29 sent `2026-10-21`), so `temperature`, `top_p` and `top_k` are
  sent rather than refused. `ApiVersion::LATEST` is still `2026-10-21` but is
  no longer the default. Claude 4.7 and later reject non-default values of
  the three parameters on either version.
- **`response::Disposition` has a new case, `Unknown`**, for the new
  `StopReason::Other`. The enum is exhaustive on purpose, so every `match`
  needs it: nothing says such a turn is whole, so don't seat it or run its
  calls. `Chat` stops with the new `Stop::UnknownStopReason`, and
  `Message::json` returns the new `JsonError::UnknownStopReason`.
- **A response with an unknown `stop_reason` now arrives as a normal
  message**, with `StopReason::Other`, where it used to be an error. In a
  batch it is a `BatchResult::Ok`, so `Ready::iter_ok` yields it. Code that
  matches `stop_reason` with a `_ =>` arm will take such a turn for whatever
  that arm assumes, and still compiles: use `Message::disposition()`, which
  says `Unknown`.
- **`StopReason` is no longer `Copy`.** Where that breaks a match by value,
  look at its `_ =>` arm too rather than only adding a `&`.
- **The server tool configs are `#[non_exhaustive]` and built with setters**:
  `WebSearch`, `WebFetch`, `UrlSources`, `UserLocation`, `ToolSearch`,
  `CodeExecution` and `SourceTool`. `WebSearch { max_uses: Some(5),
  ..Default::default() }` becomes `WebSearch::default().max_uses(5)`, and
  `add_tool` takes it directly. `Memory`, `TextEditor` and `Bash` are
  unchanged.
- **`WebSearch`, `WebFetch` and `CodeExecution` carry a `version`**, which is
  the wire `type`: serialized on its own, a config now includes it.
- **`CodeExecutionResult` is now the enum `CodeExecutionResultContent`**
  (`Result`, `Encrypted`, `Error`, `Other`), like its bash and text editor
  siblings. The old fields are on `Result`, whose `content` is typed
  (`Vec<CodeExecutionOutput>`, was raw JSON).
- **`Prompt::container` is an `Option<prompt::Container>`**, not a string.
  `Prompt::container("container_…")` still works; code that sets the field
  needs `.into()`.
- **File ids are a typed `FileId`** where they were `Cow<'static, str>`:
  `DocumentSource::File::file_id` and `BashCodeExecutionOutput::file_id`.
  Strings convert with `.into()`, and `FileId::as_str` reads one.
- **`Citation::{CharLocation, PageLocation, ContentBlockLocation}` have a
  `file_id: Option<FileId>` field**, set when the cited document came from
  the Files API. It used to be dropped.
- **Fields the API can send as `null` are `Option`s**; a `null` in one would
  have failed the response: `Citation::WebSearchResultLocation::title`,
  `WebFetchToolResultContent::Result::retrieved_at`, and
  `TextEditorCodeExecutionResultContent`'s `View::{num_lines, start_line,
  total_lines}` and `StrReplace::{old_start, old_lines, new_start, new_lines,
  lines}`.
- **`DocumentSource::Content` holds `DocumentChunk`s** (text or an image)
  instead of `ContentText`s. `DocumentSource::from_content` takes anything
  that iterates over strings, `ContentText`s, `Image`s or `DocumentChunk`s.
- **`Block::document` and `Block::document_with_citations` take any
  `Into<DocumentSource>`**, so `Block::document(x.into())` no longer infers:
  drop the `.into()`.
- **More response payloads are `#[non_exhaustive]`**, and a struct literal of
  one no longer compiles downstream. Each struct has a way to build it (for
  tests, mocks and providers):
  - `model::ModelInfo`: `ModelInfo::new(id, name)` and setters.
  - `batch::Meta`: `Meta::new(id)` (a batch just submitted) and setters.
  - `batch::Stats` and `stream::MessageDelta`: `Default` and setters.
  - `WebSearchResult`, `WebSearchToolError`, `FetchedDocument`,
    `ToolReference` and `BashCodeExecutionOutput`: a `new`.
  - `ContentText`: `From` a string.
- **So are the struct variants of `Citation`, `WebFetchToolResultContent`,
  `ToolSearchToolResultContent`, `BashCodeExecutionResultContent` and
  `TextEditorCodeExecutionResultContent`**: a pattern on one needs `..`, and
  each has a constructor in place of the literal
  (`Citation::char_location(…)`, `WebFetchToolResultContent::error(code)`).
- **`model::Models` is an alias of the new `Page<ModelInfo>`.** It derefs,
  collects and converts as before, and keeps the `has_more`, `first_id` and
  `last_id` it used to drop. Its JSON Schema is named `Page_for_ModelInfo`.
- **`batch::Status` is no longer `Copy`**: a status the crate doesn't know is
  `Status::Custom` instead of a failed poll. It is not an end, so the batch
  stays `Pending`.
- **`Client::batch_poll` returns an error for a batch that has ended with no
  results to download** (they are kept for 29 days): the new
  `client::Error::NoBatchResults`, in a `batch::Error` that hands the batch
  back. It returned `Pending` every time, so a poll loop never ended. Code
  that retries every `batch::Error` has to stop on this one.
- **`batch::BatchResult` serializes as the API sends it.** It used to write
  two `type` keys, which nothing could read back. A result of an unknown
  `type` is `BatchResult::Unknown`, where it was a parse error.
- **`Client::BATCH_URL` has no trailing slash** (see Fixed), and `Client` has
  a new public field, `files_url`.

### Added

- **The [Files API](https://platform.claude.com/docs/en/build-with-claude/files)**
  (#32), in the new `files` module: `Client::upload_file`, `files` (every
  file, as a stream that fetches pages as it is read), `files_page`,
  `files_by_id`, `file`, `download_file` and `delete_file`. An upload is a
  `(name, data)` pair or a `files::Upload` (media type, expiry, `from_path`),
  and the other methods take a file by its id or by a `File`. It is out of
  beta and needs no `Beta` flag.
- **`reqwest`'s `multipart` feature is on**, for those uploads. It adds one
  dependency, `mime_guess`.
- **Files in messages**: `Image::File`, `Block::ContainerUpload` (a file for
  the code execution container) and the existing `DocumentSource::File`. A
  `files::File` converts to the block for its media type, and
  `Block::document` and `Block::document_with_citations` take one directly.
- **The 2026 server tool versions**: `web_search_20260209` and `_20260318`;
  `web_fetch_20260209`, `_20260309` and `_20260318`; `code_execution_20260521`
  (and the older `_20250825`). `WebSearch::latest()` and `WebFetch::latest()`
  have dynamic filtering: the model searches from code, and only what the code
  prints enters the context. `CodeExecution::latest()` tells the model of the
  90-second limit on each Python cell. The defaults send what they sent
  before, so a cached prefix survives the upgrade. No beta header is needed. A
  model without programmatic tool calling (Haiku 4.5) needs
  `.allowed_callers([AllowedCaller::direct()])` on the 2026 web tools.
- **A tool version this crate doesn't know** can be sent, and loaded from a
  saved prompt: `WebSearch::default().version("web_search_…")`, kept as
  `WebSearchVersion::Custom` (likewise `WebFetchVersion` and
  `CodeExecutionVersion`).
- **Every documented parameter of those tools**: `response_inclusion`
  (`ResponseInclusion`), `use_cache`, `allowed_callers`, `defer_loading` and
  `strict`. `ToolSearch` gains `allowed_callers` and `defer_loading`. Also
  `AllowedCaller::code_execution_20260521`, and `error_message` on a tool
  search error.
- **The rest of the Message Batches API**: `Client::batches` (every batch in
  the workspace, as a stream like `files`), `batches_page`, `batch_meta`,
  `batch_results`, `batch_cancel` and `batch_delete`. Each of the last four
  takes a batch by its id or by anything that has one: `&Pending`, `&Ready`,
  `&Meta`.
- **`Pending::new`** picks up a batch whose id and prompts were saved, e.g.
  after a restart. `Ready::new`, `Ready::meta`, and `Ready::iter_missing`:
  the prompts whose result was absent or did not parse, which was only
  logged before. `Ready::iter_unknown`: those whose result is of an unknown
  type. Check both before deleting a batch.
- **`Page<T>` and `page::Query`** for the endpoints that page by item id
  (batches, models): `limit`, `after`, `before`, `Page::next`,
  `Page::previous`. The Files API pages by an opaque token, so it has its own
  `files::Page` and `files::Query`, used the same way.
- **Agent Skills**: `Prompt::container` takes a `Skill`
  (`Skill::anthropic("xlsx")`, `Skill::custom("skill_…")`), or a
  `prompt::Container` with an id, skills or both. A response's `container`
  converts into one, and reports the `skills` it loaded with their versions.
- **Search results**: `Block::SearchResult`, built with
  `message::SearchResult`, for the model to cite your own retrieval results,
  and `Citation::SearchResultLocation`.
- **Fast mode**: `Prompt::speed(Speed::Fast)`, `Usage::speed`, and
  `Beta::FastMode` for the models that still need the flag (Opus 5).
- **Cache diagnostics**: `Prompt::diagnostics` (the last response, or
  `Diagnostics::default()` on the first turn) and
  `CachedPrompt::set_diagnostics`; read the answer with
  `response::Message::cache_miss_reason`.
- **`Thinking::BetweenTools`**, Sonnet 5.5's replacement for `Disabled`.
- **`eager_input_streaming`** (fine-grained tool streaming) on
  `CustomMethodDef`, `MethodBuilder`, `ToolArgs`, `#[tool]` and `#[method]`;
  `= false` in either attribute is sent as `false`.
- **`Client::model`** retrieves one model and resolves an alias.
- **Newer Models API fields**: `ModelInfo::line` (`model::Line`),
  `lifecycle` (`model::Lifecycle`), `deprecated_at` and `retires_at`;
  `Capabilities::async_tools` and `server_tools`
  (`model::ServerToolSupport`). `Capabilities::satisfies` checks both new
  capabilities.
- **An unknown citation or server-tool result is kept as `Other`**, so it
  round-trips instead of failing the response. `Citation::cited_text` and
  `Citation::file_id` read any variant.
- **`StopDetails::kind`** (`StopDetailsKind`), the wire's `type`, which was
  dropped. From the docs; not yet captured from the live API.
- **Setters or constructors on payloads that were already
  `#[non_exhaustive]`**: `response::TokenCounts`, `Usage`, `CacheCreation`,
  `OutputTokensDetails`, `ServerToolUsage`, `StopDetails` (now `Default`),
  `Container::new` and `response::Builder::diagnostics`.
  `response::ServerToolUsage` is exported; it was the type of a public field
  that could not be named.
- A `files` example; `code_execution` now downloads the files it emits.

### Fixed

- **A batch was uploaded twice.** `BATCH_URL` ended in a slash, which the API
  answers with a 307 to the path without it, so the whole body (up to 256 MB)
  was sent again. A custom `batch_url` with a slash is normalized too.
- **A web search with dynamic filtering no longer fails to deserialize**
  (`encrypted_code_execution_result`), nor does a
  `code_execution_tool_result_error`, nor a text editor `view` of an image.
- **A `null` in a model's capabilities or token ceilings no longer fails the
  whole model list.** The reference allows it; it reads as unsupported or
  unstated.
- `Client::count_tokens` strips `diagnostics`, which the endpoint rejects.

## [1.0.0-alpha.29] — 2026-12-23

### Breaking

- **`Client::beta` adds a flag where it used to replace the header.** The
  `anthropic-beta` flags are now a set of typed `Beta`s on the client:
  `Client::beta` takes `impl Into<Beta>` and adds to it, and the new
  `Client::betas` adds several. A flag added twice is sent once, and the
  header lists the flags in a fixed order (by id), comma-separated in one
  header. A string still works and names a flag by its id; a
  comma-separated string adds each flag it lists. Code that called
  `.beta(…)` twice to *switch* flags now sends both: set the public
  `betas` field to drop one.
- **`Client::beta` (the field, `Arc<Option<String>>`) is now
  `Client::betas` (`Arc<BTreeSet<Beta>>`).**
- **`Client::INTERLEAVED_THINKING_BETA` is removed**: use
  `Beta::InterleavedThinking`.

### Added

- **`Beta`**, the `anthropic-beta` flag type, shaped like `Model`: known
  flags are variants (`InterleavedThinking` today), any other id is
  `Beta::Custom`, and a string converts to whichever it names. It is
  `#[non_exhaustive]`; `Beta::KNOWN` lists the variants and `Beta::name`
  gives the id. The client sets no flag on its own, per request or
  otherwise: the API decides what is allowed, and answers an id it does
  not know (or one the organization has no access to) with a `400`. For
  one request under other flags, clone the client (cheap) and add them.

## [1.0.0-alpha.28] — 2026-12-22

### Breaking

- **Rendered output hides thinking by default (#171).** A new
  `markdown::Options::thinking` field (with a `with_thinking()` builder,
  beside `tool_use` / `with_tool_use()`) is `false` in `DEFAULT_OPTIONS`
  and `true` in `VERBOSE_OPTIONS` (so `Options::transcript()` keeps it).
  With it off, a `Block::Thought` renders nothing, and with
  `label_thoughts` the redaction mark goes too. This changes the default
  output of `Display` for `Block`, `Content` and the types that render
  through them, `ToMarkdown::markdown()` and `ToHtml::html()`: callers who
  want reasoning in a transcript add `.with_thinking()`. A saved `Options`
  without the field deserializes with thinking hidden. The dioxus renderer
  has its own options and is unchanged.
- **`#[non_exhaustive]` on 62 public types that grow with the API**, so
  that a new wire value, variant or error case can land in a minor release
  after 1.0. A downstream exhaustive `match` on any of these enums needs a
  `_` arm, and the structs can no longer be built with a struct literal
  (`..Default::default()` included) outside the crate: start from
  `Default` (or the `From` impl) and set the public fields.
  - Enums: `model::Id`; `client::Error`, `AnthropicError`;
    `batch::Status`, `BatchResult`; `stream::Event`, `Delta`,
    `DeltaError`, `Error`; `response::StopReason`, `JsonError`;
    `prompt::ExtendError`, `ApplyEventError`, `ServiceTier`,
    `InferenceGeo`, `ExamplesError`, `Seated`; `Citation`;
    `prompt::message::Role`, `Thought`, `BashCodeExecutionResultContent`,
    `TextEditorCodeExecutionResultContent`, `WebSearchToolResultContent`,
    `WebFetchToolResultContent`, `ToolSearchToolResultContent`,
    `CacheTtl`, `CacheControl`, `DocumentMediaType`, `PlainTextMediaType`,
    `DocumentSource`, `Image`, `ImageDecodeError`, `MediaType`;
    `prompt::thinking::Thinking`, `Display`; `tool::MethodDef`,
    `ServerMethodDef`, `ToolBuildError`, `KnownCaller`,
    `KnownAllowedCaller`, `UserInputSource`, `ToolResultSource`,
    `ServerToolName`, `Choice`; `tool::bash::Known`, `ErrorKind`,
    `BashError`; `tool::bash::docker::HomeFs`; `tool::memory::Known`,
    `MemoryError`; `tool::text_editor::Known`, `EditorError`;
    `openai::ChatRole`, `ChatContentPart`, `ChatToolChoice`,
    `ReasoningEffort`.
  - Structs (each has `Default` or a `From` impl): `model::Models`,
    `Capability`, `Capabilities`, `ContextManagement`, `EffortSupport`,
    `ThinkingSupport`.
  - The skill docs' `match` blocks over `AnthropicError`, `StopReason`,
    `stream::Event`, `Delta` and `Error` were drift guards by being
    exhaustive; outside the crate they now need a `_` arm, so the guard
    moved to a unit test (`skills::tests`) that fails until every variant
    is named in the skill file.
  - `StopReason` only gains the attribute: its wire behaviour is unchanged
    (an unknown `stop_reason` still fails to deserialize), and
    `Disposition` stays deliberately exhaustive.
  - Not marked, because they are built with struct literals and have no
    builder yet: the server tool configs (`WebSearch`, `WebFetch`,
    `UrlSources`, `UserLocation`, `ToolSearch`, `CodeExecution`, `Memory`,
    `TextEditor`, `Bash`), and response payloads without a constructor
    (`ModelInfo`, `stream::MessageDelta`, `batch::Meta`, `Stats`,
    `WebSearchResult`, `FetchedDocument`, …). Enums with an `Unknown`
    catch-all (`Model`, `tool::Caller`, the tools' `Command`s) are open
    already.
- **`response::Disposition` has a new case, `Discard`**, and the enum is
  exhaustive on purpose, so every `match` on it stops compiling until it
  handles the case. It classifies `StopReason::SchemaEnforcementFailed`: the
  output never matched the output format's or a strict tool's schema.
  Discard the whole response and run none of its tool calls.
- **The client asks for API version `2026-10-21`** (it sent `2023-06-01`),
  and **refuses to send `temperature`, `top_p` or `top_k`** on it. That
  version removed the three: the API answers any of them, even at the
  default value, with a 400 on every model (`temperature: Extra inputs are
  not permitted`, captured 2026-12-22). A request that sets one, a message,
  a stream or a batch, now fails before it is sent with the new
  `client::Error::RemovedParameter`, naming the parameter and the version.
  Nothing is stripped. Either unset the parameter, or keep it with
  `Client::api_version(ApiVersion::V2023_06_01)`: for an older Claude model
  that still takes it, or another server that speaks this API (blallama).
  `Client::post` makes the check; `post_raw` does not. The version also
  rejects a `document` block in an assistant message and a cited `text`
  block in a user message, which the client leaves to the API's 400.
- **`Client::ANTHROPIC_VERSION` is removed**: use `ApiVersion::LATEST`, or
  the client's `api_version` field. The header is no longer a default
  header of `Client::inner`; it is set on each request.
- **Timestamps in the public types are `std::time::SystemTime`, not
  `chrono::DateTime<Utc>`**: `ModelInfo::created_at`, and the batch
  metadata's `created_at`, `expires_at`, `ended_at`, `cancel_initiated_at`
  and `archived_at`. `chrono` is flagged unmaintained (RUSTSEC-2026-0543),
  and 1.0 should not freeze any date crate into the API. `chrono` and
  `time` convert with `From`/`Into` (`DateTime::<Utc>::from(info.created_at)`,
  `created_at: when.into()`), `jiff` with `TryFrom`. The wire is unchanged:
  RFC 3339 strings, parsed and written by a private module on the `time`
  crate. A timestamp the platform's `SystemTime` cannot hold is a
  deserialization error. `chrono` is no longer a dependency of the crate,
  except through the `shuttle` feature.
- **`base64` is 0.23** (was 0.22). It is re-exported as `exports::base64`,
  and `base64::DecodeError` is inside a public error, so a downstream that
  names either type must be on the same version.
- **Rendering Markdown returns a `Result`.** `ToMarkdown::markdown`,
  `markdown_custom` and `markdown_verbose` return
  `Result<Markdown, markdown::Error>`, and `Markdown::try_from_events`
  replaces `impl From<Iterator<Item = Event>> for Markdown`. The writer
  (`pulldown-cmark-to-cmark` 22, with `pulldown-cmark` 0.13, both
  re-exported) can now refuse a stream of events that no Markdown parses to
  (`Error::UnexpectedEvent`); the old conversion unwrapped, and would have
  panicked. This crate's own types do not produce such a stream, so their
  calls can `?` or `expect`. `write_markdown` and `Display` still return a
  `fmt::Error`, which cannot say why.
- **The `shuttle` feature is removed**, with the
  `From<InvalidKeyLength> for shuttle_runtime::Error` impl it gated. Its
  one user, the web chat example, has been a plain axum binary since
  alpha.27. `shuttle-runtime` was the last thing keeping `chrono`,
  `proc-macro-error2` (both flagged unmaintained) and a pinned `reqwest`
  0.12 in the dependency graph.
- **The `memsecurity` feature is removed**, with `key::encrypted` and the
  `exports::memsecurity` re-export. It could no longer be built without an
  old lockfile: every `memsecurity` 3.x release is yanked on crates.io. It
  encrypted the stored key between requests, but each request decrypts it
  into a header, so the plaintext was in memory regardless; the crate says
  of itself that it is unaudited. `Key` is as it was without the feature:
  zeroized on drop, redacted in `Debug`, the header marked sensitive.
  `Key::read` returns `&[u8]`.
- **`chat::Stop::Clipped`'s message no longer says `max_tokens`**; it prints
  the stop reason, since the context window clips a turn too.

### Added

- **`Id` variants for the current Claude 5.x models**: `Opus55`
  (`claude-opus-5-5`), `Sonnet55` (`claude-sonnet-5-5`), `Haiku55`
  (`claude-haiku-5-5`), `Fable52` (`claude-fable-5-2`), `Mythos52`
  (`claude-mythos-5-2`), `Opus56` (`claude-opus-5-6`), `Sonnet56`
  (`claude-sonnet-5-6`), `Fable51` (`claude-fable-5-1`) and `Mythos51`
  (`claude-mythos-5-1`), each id as listed on Anthropic's model pages
  (2026-12-22). Mythos 5.1 and 5.2 are gated and join `GATED` in the live
  `test_ids_are_valid`.
  `Model::supports_system_role` stays `false` for all of them: Anthropic
  documents mid-conversation system messages on each, but none has been
  verified live yet (Sonnet 5 taught us why that matters).
- **`sanitize_for_anthropic` handles keywords that are not JSON Schema**,
  which models later than Claude 5.5 answer with a 400: OpenAPI's `example`
  and `x-` extensions are removed, and `nullable: true` is rewritten with
  its meaning kept (`"null"` joins the `type`, or the schema becomes one
  branch of an `anyOf` beside `{"type": "null"}`).
- **`ApiVersion`** (`V2023_06_01`, `V2026_10_21`; `LATEST`),
  `Client::api_version` and `version::RemovedParameter`. See Breaking.
- **`StopReason::ModelContextWindowExceeded` and
  `StopReason::SchemaEnforcementFailed`.** Both are documented stop reasons
  that the closed enum did not know, so a response carrying either failed to
  deserialize whole. The first (Claude 4.5 and later) is classified
  `Disposition::Clipped`, like `max_tokens`. The second (models later than
  Claude 5.5, HTTP 200, billed) is `Disposition::Discard`:
  `Message::json` returns the new `JsonError::SchemaEnforcementFailed`,
  `Message::tool_uses` stays empty, and `Chat` stops with the new
  `Stop::SchemaEnforcementFailed`, seating and running nothing. Not yet
  captured from the live API: both wire names are from Anthropic's "Handling
  stop reasons" page as read on 2026-12-22.

### Fixed

- **`sanitize_for_anthropic` removed properties that were named like a
  keyword it strips.** A field called `minimum`, `maximum`, `minLength`,
  `maxLength`, `maxItems`, `uniqueItems` or `multipleOf` vanished from
  `properties` while staying in `required`, with nothing said; the same walk rewrote data under
  `default`, `const`, `enum` and `examples`. It now strips keywords only:
  property names and data are left alone. This reaches every derived
  schema (`ToolArgs::schema`, `OutputConfig::for_type`, `schema_for`).

### Changed

- **Dependencies moved to their current major versions**: `thiserror` 2,
  `derive_more` 2, `base64` 0.23 (see Breaking), `xml-rs` 1.0, `syn` 3 (the
  derive crate), and, for tests, examples and the unpublished binaries,
  `itertools`, `strum`, `subprocess`, `rustyline`, `sha2`, `tower-http`,
  `axum-server`, `nix`, `uuid`, `getrandom` and `serde-wasm-bindgen`. Held
  back on purpose: `reqwest` 0.13 (the `shuttle` feature pins 0.12 through
  `reqwest-middleware`, and 0.13 changes the default TLS roots; the first
  reason went with the feature) and `pulldown-cmark-to-cmark` 23 (a rewrite
  that fails our markdown round-trip tests; 22 is taken, with
  `pulldown-cmark` 0.13).

### Security

- **`Cargo.lock` updated** (the workspace's lockfile; a published crate
  doesn't carry it). Clears RUSTSEC-2026-0382 (`rustls-webpki` 0.103.17),
  RUSTSEC-2026-0381 (`webpki-roots` 1.0.12) and RUSTSEC-2026-0649, -0650 and
  -0659 (`serde_json` 1.0.157). `cargo update` as a whole fails, because
  every `memsecurity` 3.5.x is yanked, so every other package was updated by
  name and `memsecurity` stays at its locked 3.5.2 (yanked; the optional
  `memsecurity` feature's fate is the owner's call). Still reported by
  `cargo audit`: `chrono`, `paste` and `proc-macro-error2` unmaintained;
  RUSTSEC-2020-0140 against a crate named `model`, which matches the
  workspace's own `chat/model` by name only.

## [1.0.0-alpha.27] — 2026-12-08

### Breaking

- **The web chat example (`chat/`) is now a tool for picking up a saved
  `Prompt` and talking to it**, such as an agent's prompt log after its
  session, in the spirit of drama_llama's `chat` example. It is not
  published; nothing in the crate changes. Removed from it: the Shuttle
  backend (it is a plain axum binary reading the API key from a file), the
  Notepad tool and the browser-side `ToolBox`, *Save Tools* and every bit of
  tool state persisted in the browser, and interrupting a reply mid-stream.
  See `chat/README.md` for what it does now.
- With that, the library's `shuttle` and `notepad` features have no user
  left in the workspace. They are kept; whether to remove them is the
  owner's call.
- **`ApplyEventError::NoBlock` and `DeltaError::NoBlock`**, new variants for
  a delta (or, for `ApplyEventError`, a block stop) with no content block to
  apply it to. A downstream exhaustive `match` on either enum needs an arm.

### Deprecated

- **`Id::Sonnet45` and `Id::Sonnet45_20250929` are `#[deprecated]`.** Sonnet
  4.5 was retired from Anthropic's first-party API on 2026-11-30 (the API
  now answers 404 "It was retired on 2026-11-30"); CI's live
  `test_ids_are_valid` caught it, and the ids join its `RETIRED` list. The
  variants stay in the enum, as Opus 4.1's did: third-party hosts (Bedrock)
  may still serve the model, reachable via a custom [`Client::base_url`].
  Referencing either now warns, and they'll be removed in 2.0. Sonnet 5.5
  is Anthropic's recommended replacement.

### Fixed

- **`Prompt::handle_stream_event` returns an error where it could panic.**
  A `content_block_delta` or `content_block_stop` arriving when the turn had
  no blocks underflowed `content.len() - 1`: a panic wherever overflow
  checks are on (debug builds, tests), otherwise an `UnexpectedIndex` with
  `max: usize::MAX`. `Content::push_delta` unwrapped the last block, which
  `FilterExt::with_message` reached on a delta before any block in every
  build. A malformed or out-of-order stream from the network could panic the
  caller (an abort under this workspace's release profile). Now:
  - a delta or stop with no block returns `ApplyEventError::NoBlock`
    (`DeltaError::NoBlock` from `Content::push_delta`, which also reaches
    `FilterExt::with_message` as `stream::Error::Delta` instead of a panic);
  - an event inside a response before `message_start` (the last message the
    user's, or no message) returns `ExpectedAssistant` or `EmptyPrompt`. It
    was written into the user's message before: a block start or delta was
    appended to it, and an assembled `Message` event replaced it. A block
    start or stop on an empty prompt was ignored without an error;
  - a block stop with the wrong index reports `max` as the last block's
    index, as a delta does, not the block count.

  The prompt is left unchanged when an event is refused.

## [1.0.0-alpha.26] — 2026-11-17

### Added

- **`WebFetch::url_sources`**: which parts of the conversation the web fetch
  tool may take URLs from (Anthropic's `url_sources` parameter). A
  `UrlSources` has one optional key per source, each omitted from the wire
  when unset, so a default `WebFetch` serializes as before:
  - `user_input`: a `UserInputSource`, `All` or `None`. It has no filter
    variants, so an `only`/`except` here can't be built.
  - `client_tool_results`: a `ToolResultSource<Cow<'static, str>>`, `All`,
    `None`, `Only { tools }` or `Except { tools }`, naming client tools.
    `ToolResultSource::only(["a", "b"])` / `::except([…])` build the
    filters.
  - `server_tool_results`: a `ToolResultSource<ServerToolName>`, whose
    filters name `ServerToolName::WebSearch` or `ServerToolName::WebFetch`.

  A filter's tools are `SourceTool`s, serialized
  `{"type": "tool_reference", "name": …}`. That is not the tool-search
  `ToolReference`, which is keyed `tool_name`. The web fetch `error_code`
  docs list `url_not_in_prior_context`, the error for a URL found only in
  excluded sources.

### Breaking

- `tool::WebFetch` has a new public field; a struct literal needs it, or
  `..Default::default()`.

## [1.0.0-alpha.25] — 2026-10-18

### Breaking

- **`Key` no longer implements `Display`.** It wrote the raw key out to
  anything formatting it (`to_string()`, `format!("{key}")`, a log line).
  Use `Key::read()` for the bytes; the encrypted (`memsecurity`) variant's
  return value is zeroized on drop.

### Fixed

- **`Key`'s `Debug` is redacted.** The unencrypted `Key` derived `Debug`,
  which printed the key's raw bytes (`Key { mem: [115, 107, …] }`) wherever a
  `Key`, or anything holding one, was `{:?}`-formatted. Both variants now
  print `Key([REDACTED])`.
- **The encrypted `Key` implements `ZeroizeOnDrop`**, as the unencrypted one
  already did. Its ciphertext is a `memsecurity::ZeroizeBytes`, which already
  zeroized on drop; the marker makes that guarantee visible to bounds. A test
  asserts both variants implement it.

## [1.0.0-alpha.24] — 2026-10-14

### Changed

- **Dependencies refreshed to clear RustSec advisories.** rustls 0.23.46
  (RUSTSEC-2026-0346..0349); the optional `shuttle` feature now uses
  shuttle-runtime 0.57 (0.51 pulled in rustls 0.21, rustls-webpki 0.101 and
  h2 0.3, each with open advisories).
- **bashd parses PEM with `rustls::pki_types`** instead of the unmaintained
  rustls-pemfile (RUSTSEC-2025-0134). A malformed PEM error now names which
  input was bad.

## [1.0.0-alpha.23] — 2026-10-14

### Added

- **Markdown for reading a transcript exactly** (`markdown` feature). Four
  options on `markdown::Options`, each off by default so existing output is
  unchanged, and a preset, `Options::transcript()`, with all of them plus the
  system prompt, tool use and results, and no attributes:
  - `verbatim` (`.verbatim()`): text and thinking pass through exactly as
    given. Parsing and rendering them again normalized them (`-` list markers
    became `*`, `[` became `\[`), so a reader did not see what a model saw.
    Markdown output only: HTML rendering ignores it.
  - `readable_tools` (`.readable_tools()`): a tool call renders as
    **Tool call** `name` (`id`) and its input as pretty JSON; a result as
    **Tool result** for `id` (", an error") and its content with the same
    options. A prompt's tool blocks rendered as compact one-line JSON, so a
    result's text arrived as one escaped string (a 64 KB line, in an Agora
    seed-runner prompt).
  - `tools` (`.with_tools()`): a `Prompt`'s tool definitions, under a
    **Tools** heading after the system prompt.
  - `label_thoughts` (`.label_thoughts()`): thinking under a **Thinking**
    label, and **Thinking** (redacted) where it was redacted (it rendered as
    nothing).
  - `settings` (`.with_settings()`): a `Prompt`'s settings (everything but
    the system prompt, tools and messages: model, `max_tokens`, thinking,
    `tool_choice`, `output_config`…) as JSON, under **Settings**.
  - `separators` (`.separators()`): a horizontal rule before each message,
    so a message's heading can't be mistaken for a heading in the content
    before it.
  - Under `readable_tools`, a message of tool results is headed **Tool**
    even when its last result is an error (each result says its own); and
    with `tools`, a definition is shown whole, `strict` included.

### Breaking

- `markdown::Options` has six more public fields; a struct literal needs
  them, or `..Default::default()`.

### Not changed (noted)

- Without `readable_tools`, a tool block in a prompt still renders as compact
  JSON with its `type`, while `tool::Use` and `tool::Result` rendered on
  their own are pretty JSON without it. Unifying them changes default output
  (and its tests); left for a decision.

### CI

- Codecov: absolute 90% targets for the project and the patch, replacing the
  default that failed any drop below the parent commit.

## [1.0.0-alpha.22] — 2026-10-07

### Added

- **`prompt::message::Thought`: a thinking block on its own.** The
  `thinking` / `redacted_thinking` variants of `Block` as a type of their
  own, wire-identical to the block (`From<Thought> for Block`,
  `TryFrom<Block> for Thought`), with `Content::thoughts()`. For a record
  that keeps a turn's thinking without holding arbitrary content: unlike
  `Block`, whose tool results hold `Content`, its `json-schema` schema does
  not recurse and inlines completely.

- **`json-schema` feature: `schemars::JsonSchema` for the wire types**, so a
  downstream crate can put them in its own documented API (an OpenAPI spec
  generated by `aide`, say). Covers `Prompt` / `CachedPrompt`; the message
  types (`Message` and the role-pinned `UserMessage` &c., `Content`, `Block`
  and everything a block holds: images, documents, citations, server-tool
  results, cache control); `response::Message` with its usage and stop
  types; the tool types (`MethodDef`, `CustomMethodDef`, the server tools,
  `tool::Choice`, `tool::Use`, `tool::Result`, callers); `Thinking`,
  `OutputConfig` and `Effort`; `stream::Event` / `Delta` / `MessageDelta`;
  `model::Model` / `ModelInfo`; `client::AnthropicError`; and the batch
  request body (`batch::Prompts`, `Pending`), `batch::Meta` and `batch::Id`.
  Off by default and adds no dependency (`schemars` already is one).

  The schemas describe the JSON serde produces and accepts, under each
  `schemars` contract: `Content` is a string or an array of blocks when
  deserialized but always an array when serialized; a role marker is its one
  role string; `CustomMethodDef` carries the checks its deserializer makes;
  `#[serde(tag = "type")]` structs (which `schemars` doesn't model) get
  their `type` property. Every captured wire fixture under `test/data` is
  validated against them in the offline gate. They keep `$ref`/`$defs`:
  they are for documentation, and `schema-inline` (which governs the
  schemas this crate *sends*) is unaffected.

## [1.0.0-alpha.21] — 2026-10-05

### Breaking

- **Cache placements that Anthropic would reject now return a
  `CacheError` instead of building the request.** The 1-hour and automatic
  placements are fallible: `Prompt::cache_1h` / `cache_with` /
  `auto_cache` / `auto_cache_1h` / `auto_cache_with` return
  `Result<Prompt, CacheError>`, `Prompt::cache_windowed_1h` /
  `cache_windowed_with` return `Result<(), CacheError>`, and on
  `CachedPrompt` so do `cached_1h`, `cache_1h`, `cache_windowed_1h` /
  `_with` and `set_auto_cache` / `set_auto_cache_1h` (the `&mut` ones leave
  the prompt unchanged on an error). Add a `?` — `Prompt::default()
  .system(s).auto_cache()?`. The 5-minute block placements (`cache`,
  `cache_windowed`, `CachedPrompt::cached` / `cache`) keep their
  signatures: they can only clash with a 1-hour marker at or after theirs,
  which already caches that prefix for longer, so they skip that marker.
  `Stop` gains `Stop::Cache` (it is `#[non_exhaustive]`, so a `_` arm
  already covers it).

- **Deserializing a `Prompt` requires `model`, `messages` and `max_tokens`**,
  matching Anthropic, which 400s with `<field>: Field required`. The
  container-level `#[serde(default)]` is gone (every other field still
  defaults), so a body missing one is a serde `missing field` error instead
  of silently becoming e.g. a 4096-token request. This lets drama_llama's
  blallama return the same 400 as Anthropic. Anything a `Prompt` serialized
  (the chat demo's exports, persisted prompts) already has all three and
  still loads; add them to hand-written bodies. `CachedPrompt` deserializes
  through `Prompt`, so it is stricter the same way.

- **`chat::BudgetPolicy` and `tool::bash::Network` are `#[non_exhaustive]`.**
  Downstream `match` on either now needs a `_` arm. Planned variants — a
  dispatch-once final word (#136) and an egress `Allowlist` (#87) — can then
  land without further breaks.

- **With `schema-order-check`, an authored tool schema declaring a required
  property after an optional one is now rejected**: a compile error under
  `#[derive(ToolArgs)]`; `ToolBuildError::InvalidInputSchema` from
  `MethodBuilder::build` (and so from `TryFrom<MethodBuilder>` /
  `try_add_tool` given a builder); and a panic from `ToolArgs::definition`.
  `#[tool]` can't see its args' fields, so it emits a `#[cfg(test)]` test per
  method (`__misanthropic_schema_order_{tool}_{method}`) that builds the
  definition — a misordered args struct fails your `cargo test`. Received
  schemas are checked structurally only, so a `Prompt` written elsewhere
  still deserializes: deserializing a `Prompt` / `CustomMethodDef`,
  `CustomMethodDef::try_from(Value)` and `from_serializable`; opt an import
  in with the new `CustomMethodDef::try_from_checked`. Move required fields
  first, or reach for `MethodBuilder::build_unchecked` /
  `default-features = false`. Top-level properties only; `#[serde(flatten)]`ed
  fields and `with` types are left to the runtime check. A `#[tool]` impl
  inside a fn body trips `unnameable_test_items` in test builds; allow it on
  the enclosing fn, or move the impl to module level so its tests run.

- **`ToolBuildError` gains a `Json(serde_json::Error)` variant**, so an
  exhaustive `match` on it needs an arm. Its `InvalidInputSchema` message now
  reads "because", not "becuase".

- **Turn order rejects abandoning an in-flight server tool** — new
  `TurnOrderError::UnfinishedServerToolUse`. A `server_tool_use` no result in
  its turn answers (a `pause_turn` turn) admits only an assistant
  continuation; a user or system turn after it was accepted client-side and
  400'd on the wire (live-probed). `check_turn_order`, `push_message` and
  `Prompt::seat` now refuse it (a system note buffers instead). A
  programmatic call's container awaiting client `tool_result`s is not in
  flight, and a system turn after a result still needs that result to answer
  every use in the turn.
- **`Chat::run` hands everything back: `Ok((chat::Parts, State))` or
  `Err(chat::Error<State>)`** (was `Ok((Prompt, State))` or a bare
  `BoxError`, which dropped the prompt, the state, the tools and any
  buffered system note). `Parts { prompt, pending, toolbox, .. }` also
  carries the `Chat`'s configuration (hook, budget, caching, usage sink), and
  `Chat::from_parts(transport, parts)` rebuilds the same `Chat` from it — a
  note still buffered is seated after the next beat instead of lost. The
  `Error` carries the same (`kind`, `prompt`, `pending`, `state`, plus
  `toolbox_mut()` / `into_parts()`), implements `std::error::Error`, and
  stays `Send + Sync`, so `?` into a `BoxError` still works; `kind` is the
  new `chat::Stop`: `Clipped` and `Unusable` (see *Fixed*), or `Transport` /
  `Beat` / `Tool` / `TurnOrder` wrapping what used to be the bare error. The
  prompt is legal to resend, and a `Chat` whose prompt awaits the model
  (ending in a user or system turn, or a paused one) now **answers it before
  asking for a beat** — so resuming is a loop:

  ```rust
  let mut error = match chat.run((), &mut next_beat).await {
      Ok((parts, ())) => return Ok(parts.prompt),
      Err(error) => error,
  };
  // Clipped: nothing was seated or run — raise max_tokens, resume.
  error.prompt.max_tokens = error.prompt.max_tokens.saturating_mul(two);
  (chat, _) = error.resume(transport.clone());
  ```

  The toolbox is still torn down at the end of every run (so giving up on
  an `Error` leaks nothing) and prepared again by the next — `on_init` runs
  once per run — and what its tools pushed in between is delivered then.

### Added

- **`Prompt::check_cache`** checks a request's `cache_control` markers
  against the rules Anthropic 400s on, as a `CacheError` naming the
  offending `Breakpoint`s by Anthropic's own paths (`messages.2.content.0`):
  a tool result marked twice (on itself and in its content); more than 4
  markers (the automatic slot counted); a 1-hour marker after a 5-minute
  one (`tools` → `system` → `messages`, the automatic slot last); and an
  automatic slot whose TTL differs from a marker on the block it lands on
  (where Anthropic lands it: the last block that isn't thinking, a
  server-tool result included). The placements never fail it; hand-placed
  markers can, so `Chat` runs it before every request (unless the transport
  ignores markers) and stops with `Stop::Cache`, taking back the beat that
  request would have carried; a pushed note goes back to the front of the
  tools' queue, for a resumed `Chat` to deliver first. Under `Chat::cache`'s
  rolling window (a `breakpoint_after_assistant` transport), each request is
  also checked against the window its reply will get, where that turn will
  sit, so a turn the window can't legally mark is refused before it is paid
  for; a 1-hour window under a 5-minute `tools` / `system` marker, which no
  turn could carry, before a beat is taken. A turn that still can't be marked
  once seated (a hook reshaped it, or it ends in a server-tool result) is
  taken back rather than seated, its paid-for reply lost.
  Also `Block::cache_control`, `MethodDef::cache_control`,
  `CacheControl::ttl` and `CachedPrompt::cache_with`.

- **`schema-order-check` (default-on) enforces required-before-optional
  property order in tool input schemas** (#141). Anthropic and local grammar
  engines like drama_llama generate in `properties` order (the live probe
  found 0/24 optionals hoisted), while an engine following the
  structured-outputs docs hoists required properties first — so
  required-before-optional is the one layout every engine generates
  identically. It matters because field order changes what the model
  generates (reasoning must precede the answer), more so on smaller models.
  The feature enables `schema-order` (without `preserve_order` the check
  would see alphabetical order).

- **`CustomMethodDef::try_from_checked`** imports third-party tool JSON held
  to `MethodBuilder::build`'s authoring checks, property order included;
  `try_from` / `from_serializable` receive it as written. It returns a typed
  `ToolBuildError`: `InvalidInputSchema` for a misordered schema, the new
  `Json` variant for a value that isn't a tool definition.

- **`blallama` feature and `just test-blallama <model>`: live `Chat`
  scenarios against a local Anthropic-compatible server** (drama_llama's
  `blallama`; the recipes default to `http://127.0.0.1:11436`, overridden by
  `BLALLAMA_URL`). Local runs only: the tests skip unless `BLALLAMA_URL` is
  set, with `BLALLAMA_MODEL` naming the model, which keeps them out of CI's
  `--all-features` builds. They run the scenario table's
  live-able rows — a plain turn, stop sequences, a clip mid-call, a forced
  tool call through a `FinalWord` wrap-up, system notes, a notification —
  and hold every response to Anthropic's shape, so a server deviation
  surfaces as a failure. The offline table (68 rows over `MockTransport`)
  asserts the requests, turn shapes, calls run, usage and wire legality of
  every request and hand-back.
- **`just test-equivalence <model>`: a live warm-vs-cold KV-cache check.** A
  greedy (`top_k: 1`) conversation runs with blallama's cache reuse — a long
  answer, a forced tool call copying a long passage full of escapes and
  multi-byte text, a stop-sequence cut, a clipped turn retried in full — and
  then every recorded request is replayed cold, after tiny prompts evict
  every prefix-cache slot (the replay must read nothing from cache). Each
  reply must match its warm twin byte for byte, from a prompt of the same
  size; a mismatch names the block and char where they part, with context
  and the warm request's reuse, and gets a control. A request that read
  back the previous turn's generated tokens (the tip, `read_k > T_{k-1}`,
  which warm decoded one token at a time and cold prefills in a batch) gets
  the **matched-schedule** control: request `k-1` replayed cold must match
  warm `k-1` byte for byte, regenerating the tip as warm did, then request
  `k`, sent with no flush on that fresh tip, must match warm `k`. Both
  match: **tip schedule (explained)**, passed with a note. Only `k-1`
  matches: **cache failure**, failed. `k-1` doesn't: **upstream
  nondeterminism**, explained and warned about when warm `k-1` already
  differed from its own cold replay, and otherwise failed on a server
  declared to run one slot (`BLALLAMA_CACHE_SLOTS=1`, the recipe's
  default; `just test-equivalence <model> <slots>`), warned about on any
  other. Any other mismatch is replayed cold again: two cold replies that
  agree are **cache suspect** and fail, two that differ are
  **nondeterminism**, warned about loudly. Since the matched control can't
  tell a schedule from a fault the tip match repeats every time, every tip
  is also bounded by the previous request's output tokens plus a small
  slack for a stop sequence's overrun: a **tip overread** fails, even when
  the replies match. Any difference in prompt size fails, and so does a
  mismatch with no control. The table shows each request's tip, control
  and class, marks steps dropped for `max_tokens` or too many tool rounds,
  and the run fails early unless the forced call and its result round were
  both seated. Offline, simulated servers cover each class: a tip
  schedule passes with a note, a tip that drifts with the cache's history
  is a cache failure, cold nondeterminism upstream of a tip warns or fails
  by slot count, an overread tip fails, cold nondeterminism warns, and a
  stale cache fails. Start blallama with `--no-penalty` (a repetition
  penalty resumes warm but is rebuilt cold) and `--cache-slots 1` (other
  sequences in the unified KV cache change logits); the test skips unless
  `BLALLAMA_EQUIVALENCE=1` too, which only the recipe sets, since it
  evicts every cache slot.
- **`just test-cache <model>`: a live multi-turn prompt-caching check.** One
  `Chat` run of ten beats (four with a tool round) over a ~6.5k-token
  system prompt, cached as a long conversation should be (`Chat::cache` plus
  a system marker). Every request prints its input / written / read tokens,
  its tip (read past what Anthropic would) and latency, and must read back
  what the previous request cached, by Anthropic's own math for where the
  markers sit; keep `input` small; and spend no more time beyond decoding
  than prefilling its uncached tokens takes at the run's measured cold rate,
  so a server that reports reads but re-prefills fails. The same beats run
  against Anthropic as the paid reference (`just test-cache-anthropic`,
  about 3 cents on Haiku 4.5; `#[ignore]`d and also opt-in through
  `MISANTHROPIC_PAID_CACHE=1`, so CI's live gate doesn't pay for it), and
  offline against a simulated healthy and broken cache. A long variant —
  twenty beats, nine reading ten days of a logbook — grows the conversation
  itself by many thousands of tokens: on blallama by default (`just
  test-cache <model> long` alone), on Anthropic only as `just
  test-cache-anthropic long` (about 8 cents). On blallama, a run that finds
  the server warm (nothing prefilled enough to measure a rate) is timed
  against `BLALLAMA_PREFILL_RATE` tokens a second (420 by default, measured
  on Qwen3.6), and every request's prompt plus `max_tokens` must fit
  `BLALLAMA_N_CTX` (32768 by default; the long run asks for 4096 tokens, as
  Qwen3.6 renders each turn's reasoning back into the prompt).

- **`Message::unfinished_server_tool_uses()`**,
  **`Block::server_tool_result_id()`** and **`Caller::tool_id()`** — the pieces of the rule above: which server
  tool calls a turn leaves in flight, which use a server-tool result answers,
  and which container made a programmatic call.

- **`Prompt::user(content)` — an infallible opening turn** (#125), plus
  `impl From<&str> for Prompt`. A lone turn of text, image or document
  content is always legal, so the line every program starts with needs no
  `Role` import and no `?`: `client.message(Prompt::user("What is 2+2?"))`.
  (`tool_result` content is the exception; `add_message` is the checked
  path.)
- **`response::Disposition` + `response::Message::disposition()` — what a
  driver must do next with a turn** (#125): `Paused` (`pause_turn`),
  `Clipped` (`max_tokens` — never dispatch its tool calls), `ToolUse`, or
  `Done` (`end_turn` / `stop_sequence` / `refusal`). Exhaustive on purpose,
  so a new disposition breaks every driver's `match` at compile time. A
  response with no `stop_reason` (a provider that doesn't report one) is
  classified from its content: `ToolUse` if it calls tools, else `Done` — so
  a transport that omits it on a truncated turn bypasses the `Clipped` guard.
- **`tool_uses()` on `response::Message` and `Content`** — every client
  `tool::Use` in the turn, in order (the existing `tool_use()` returns only a
  trailing one). The response's is gated like `tool_use()`: empty unless
  `stop_reason` is `tool_use`, so a refused or truncated turn's calls never
  reach dispatch. `Content::tool_uses()` is the raw view (what `disposition`
  infers a stop-reason-less `ToolUse` from). The README, skills and tool
  examples (`strawberry`, `bash`, `text_editor`, `python`,
  `interleaved_thinking`) now dispatch through it and answer every call in one
  user turn; `tool_use()` is complete only when parallel tool use is disabled.

### Changed

- **`BudgetPolicy::FinalWord` asks for words.** The wrap-up call now goes out
  with `tool_choice: none` (the prompt's own `tool_choice` is restored after)
  instead of letting the model call tools only to answer them with synthetic
  errors. A transport with `Quirks::tool_choice_not_respected` gets the prompt
  unchanged, and calls a wrap-up makes anyway are still errored.
- **A streamed `max_tokens` clip's `Event::Message` now holds the open
  call.** Raw `Content::tool_uses()` on a clipped streamed turn now sees it,
  as on the non-streaming path; `response::Message::tool_uses()` stays empty
  and the turn is still `Disposition::Clipped`, so nothing dispatches.
  `with_tool_use` still never yields it. Only a `max_tokens` stop seats it:
  a call left open with no stop reason is still dropped.

### Fixed

- **Mixed cache TTLs built requests Anthropic rejects.** `cache_1h()` after
  `cache()`, `auto_cache_1h()` over a 5-minute marker, or `Chat::cache` with
  a 1-hour TTL over a seeded 5-minute marker each sent a 400 ("a ttl='1h'
  cache_control block must not come after a ttl='5m' cache_control block").
  So did a 5-minute automatic slot on a last block marked 1-hour — an
  undocumented rule the free `count_tokens` probes (claude-haiku-4-5,
  2026-09-30) turned up: "When both are specified on the same block, they
  must have matching TTLs". These are now `CacheError`s, before anything is
  sent.
- **A `cache_control` inside a tool result's content went uncounted.**
  Anthropic reads it as the tool result's own marker (its errors name the
  `tool_result` block), so it counts toward the 4 and the TTL rules, and a
  tool result takes one: on itself, or on one block of its content
  ("cache_control may not be specified within `tool_result.content`",
  probed on `count_tokens`). `check_cache` now counts it and reports a
  second one as `CacheError::Nested`; `Block::cache_with` on a tool result
  replaces the one in its content, and `uncache` (and so the window's
  eviction) clears it.
- **Cache markers past Anthropic's limit of 4.** A fifth `cache_control` is
  a 400 ("A maximum of 4 blocks with cache_control may be provided"), not
  the silent keep-the-last-4 the `CachedPrompt` docs promised, and the
  top-level automatic slot counts as one (probed on the free
  `count_tokens`). `Prompt::cache` / `CachedPrompt::cache` every turn used to
  pile up one marker per call; `cache_windowed*` counted a message once
  however many of its blocks were marked, ignored the automatic slot, and
  never trimmed its own window. Now `cache`, `cache_windowed*` and
  `auto_cache` / `set_auto_cache` (and so `Chat::cache`) never take a
  request past 4: they slide a window over the messages, always keeping
  the newest marker (the tail's, which the next request hits), then
  evicting the oldest 5-minute message markers first and a 1-hour one only
  when no other 5-minute one is left — never the `tools` / `system` ones or
  the automatic slot — and place nothing when those already hold every
  slot. So `cache` after four 1-hour message markers evicts the oldest of
  them rather than leaving the tail unmarked. An evicted marker costs no
  cache hits while a kept one sits within the API's ~20-block lookback
  after it and its entry is alive (its TTL, refreshed by each hit); a
  1-hour anchor is kept because, after a pause of more than five minutes,
  its entry is the one left. The docs also note the TTL rule:
  a 1-hour marker after a 5-minute one is a 400.
- **`ToolBox` offered its tools in a per-instance order.** Tools lead the
  cached prefix, but `definitions()` iterated a `HashMap`, so two boxes
  holding the same tools (identical agents, or one agent across a restart)
  usually rendered them differently and shared no prompt cache. They now
  render in insertion order (a re-added tool keeps its place), so a box
  registered in a fixed order renders the same prefix every time, and
  appending a tool leaves the earlier tools' cached prefix intact.
- **A streamed turn clipped mid-call assembled without the call.** On a
  `max_tokens` clip the wire streams a call's input only through its last
  completed member and never sends `content_block_stop`; `with_message`
  dropped the open block, so the turn differed from its non-streaming twin.
  Assembly now closes it at turn end — its open containers closed, a
  trailing scalar kept; failing that, completed members only (a member cut
  mid-value is dropped whole) — which matches the twin's `tool_use` input
  exactly in both captures (`test/data/stop/clip_*`).
- **A streamed turn's assembled usage double-counted.** `with_message` added
  the `message_delta` usage to `message_start`'s, but the delta's is
  cumulative for the turn — so a captured turn billed 685 in / 34 out
  assembled as 1370 / 44, and a server-tool turn summed its start and final
  input. The delta's counters now replace the start's, keeping any it omits
  (older deltas report only `output_tokens`; none carry the cache TTL
  breakdown). Every captured stream now assembles to its final report, and to
  its non-streaming twin's usage where one exists. `Chat::track_usage` sums
  whole responses, so it was off only behind a transport that streams.
- **Chat demo ran tool calls before the turn's stop reason arrived.** The
  frontend dispatched on `stream::Event::ToolUse`, which fires as the block
  closes — before `message_delta` — so a refused or truncated call could
  run. It now dispatches from the assembled `Event::Message` via
  `tool_uses()`, and answers parallel calls in one user turn instead of one
  turn per result. The `with_tool_use` / `Event::ToolUse` docs and the
  streaming skill now say to display from that event, not dispatch.
- **Chat demo seated refused / clipped turns.** A `Refusal` or `MaxTokens`
  turn holding an unanswered `tool_use` stayed in the history on both sides,
  so the next message 400'd. Both now drop the turn and rewind past the
  message that prompted it (a user turn can't follow a user turn), and the
  UI says why. The decision lives in `model::turn` (`Disposition`, `reply`,
  `rewind`), unit-tested against parallel, refused and clipped turns.
- **`Chat` no longer dispatches tool calls from a `max_tokens`-clipped turn**
  (#124). A clipped turn's `tool_use` can be valid JSON missing arguments the
  model never emitted; `Chat` seated it and ran the calls anyway. The loop now
  matches on `Disposition`: a `Clipped` turn (the `BudgetPolicy::FinalWord`
  wrap-up included) is never seated or dispatched, and `run` hands the
  un-advanced prompt back as `Stop::Clipped` — raising `max_tokens`,
  nudging the model, or giving up is the caller's policy.
- **`Chat` runs client tool calls only from a `tool_use` turn** (or a paused
  one). It dispatched by content, whatever the stop reason — but a
  `refusal` can cut a `tool_use` short, and so can a `stop_sequence`
  matched inside the call's input: captured live, the API closes the block
  as valid JSON truncated at the match, stopped `stop_sequence`, in both
  the non-streaming and SSE paths (`test/data/stop/`). A finished (`Done`)
  turn that still calls client tools is now `Stop::Unusable`: none run, and
  the whole turn is dropped (with any paused turn it continued), never
  stripped — stripping could strand a `server_tool_use`. Calls an
  `on_assistant` hook seats still run.
- **`Chat` never seats a finished turn that cuts a server tool short.** A
  refusal (or `end_turn`) leaving a `server_tool_use` unanswered — in its
  own content, or in the paused turn it continued — was seated as a dead
  turn nothing would ever answer, and the next beat 400'd. It is now
  `Stop::Unusable` like a finished turn with client calls, dropped whole.
- **A resumed `Chat` drops a paused turn it resumed, when it must.** A run
  seeded with a paused tail (a resume after, say, a transport error) didn't
  know where that turn started, so an unusable continuation or a budget
  hand-back left the in-flight turn in place. It now tracks the tail's
  paused turn from the start.
- **`Chat` hands back with a legal tail.** Exhausting the round budget
  mid-pause drops the in-flight paused turn whole, and a system turn left
  trailing by a hand-back (seated right before the call, or flushed by
  synthetic results) goes back to the pending buffer and re-seats after the
  next beat, instead of making that beat a `BadTransition`. The paused turn is
  tracked from where it was first seated and only within the round's own
  seating — a continuation seated after a flushed note no longer leaves the
  turn's start behind, and a hook that redacts a paused turn no longer makes
  the drop take earlier beats with it. System notes seated inside the dropped
  turn are re-buffered instead of lost, and a `FinalWord` wrap-up that pauses
  is no longer seated as an unresumable tail.
- **`Chat` drives a round on a beat that merges into the tail.** It skipped
  the model call whenever a beat left `messages.len()` unchanged, so a user
  beat merging into a user tail (e.g. the synthetic results a budget hand-back
  leaves) was silently never answered. It now asks `Seated::advanced`.
- **`Chat` no longer seats an empty assistant turn.** A refusal with no
  content, or an empty `end_turn`, was seated as a turn with no blocks, and
  the API rejects an empty turn — so the next request 400'd. Such a turn now
  reaches the `on_assistant` hook (which may still seat something) but is
  otherwise dropped, and the caller's next beat follows the previous tail.
- **A round that seats nothing no longer strands a system note.** A note
  seated right before the model call (a user + system beat, say) followed by
  a turn that seats nothing — a bare refusal, an empty `end_turn`, a hook
  returning nothing or only a system verdict — left a `[…, user, system]`
  tail, and the next beat failed with `Stop::TurnOrder` (system → user). The
  note now goes back to the pending buffer and follows the next beat, and a
  paused turn a hook left uncontinued is dropped whole.
- **A beat, or an `on_assistant` return, that breaks turn order is seated
  whole or not at all.** A hook returning, say, a `tool_use` turn followed by
  a user turn got `Stop::TurnOrder` with the `tool_use` turn already seated
  and unanswered — a hand-back no beat could legally follow — and a
  multi-message beat failing part-way left its first messages seated. The
  seating now rolls back.

## [1.0.0-alpha.20] — 2026-09-28

### Added

- **`MockTransport` — a scripted, recording `Transport` for offline tests**
  (new non-default `mock` feature, meant for downstream
  `[dev-dependencies]`; no new dependencies, runtime-agnostic). Generic over
  the prompt type (`MockTransport<Prompt>`, `MockTransport<CachedPrompt>`),
  it records every request as the JSON that would have hit the wire
  (`requests()`, `last()`, `len()`), answers from a FIFO script of
  `mock::Outcome`s — replies or `client::Error`s — and, with
  `MockTransport::with(|prompt| …)`, from a closure once the script runs
  out. Request *n* is always paired with the *n*th scripted outcome, however
  sends interleave. An exhausted script with no closure **panics** rather
  than returning an error, so retry or fallback logic under test can't
  swallow a missing reply. `yields(n)`, `events()` and `peak_in_flight()`
  let a test assert on overlap and ordering; `with_quirks` and
  `with_concurrency` set what the transport reports.

  `mock::Reply` builds the canned `response::Message`s — `mock::text`,
  `tool_use` (or `.call(tool::Use)` for a chosen id), `refusal` (with
  `StopDetails`, which downstream can't otherwise construct), `max_tokens`,
  or `message` for a captured fixture — with synthetic usage via `.usage`,
  `.cache_read`, `.cache_write` and `.counts`. `mock::http_error(status,
  retry_after)` scripts the `AnthropicError` the `Client` reports for a
  status, `retry-after` included on `429`/`529`.

  ```rust
  let mock = MockTransport::new()
      .then(mock::text("Hello!").usage(10, 2).cache_read(100))
      .then(mock::http_error(529, Some(3)));
  ```

## [1.0.0-alpha.19] — 2026-09-25

### Fixed

- **An error with an unrecognized `type` now keeps its HTTP status.** A
  non-OK response whose body parses as an error of a `type` the crate
  doesn't know (e.g. `"unknown"` from an Anthropic-compatible server) became
  `AnthropicError::Unknown { code: None, .. }`, dropping the status, so
  `status()` returned `None` and a caller's "retry 5xx" rule couldn't fire.
  `Client::get`/`post` now fill `code` from the response status when the
  body didn't supply one. Known variants are unchanged (their `status()` is
  still the one implied by their `type`). An SSE `error` event mid-stream
  has no HTTP status to take, so an unknown `type` there is still
  `code: None`.

## [1.0.0-alpha.18] — 2026-08-30

### Fixed

- **Batch `errored` results now surface the real API error instead of
  `"unknown error: error: "`.** The batch results JSONL wraps an errored
  item's error in the same envelope as a top-level HTTP error —
  `{"type":"errored","error":{"type":"error","error":{"type":"...","message":"..."}}}`
  — but `BatchResult`'s `Deserialize` fed the whole envelope to
  `client::AnthropicError`, whose `Deserialize` expects the inner object
  directly. The mismatched `"type": "error"` fell through to
  `AnthropicError::Unknown` with an empty message, discarding the actual
  error. The `errored` arm now unwraps the inner `error` object when the
  envelope shape is present, falling back to the bare shape otherwise.

## [1.0.0-alpha.17] — 2026-08-21

### Breaking

- **`Client::batch_poll` returns `batch::Error<P>` instead of `client::Error`,
  and `Pending<P>`/`Prompts<P>` no longer implement `Clone`.** `batch_poll`
  takes its [`Pending`] by value, so any transient failure — a gateway 503, a
  reset connection — destroyed a batch that was already submitted, already
  being billed, and not reconstructible from its id. `batch::Error` carries the
  `Pending` back out in the error:

  ```rust
  match client.batch_poll(pending).await {
      Ok(batch) => { /* … */ }
      Err(batch::Error { client_error, pending }) => {
          // The batch survived. Retry it, or persist it before giving up.
      }
  }
  ```

  There is deliberately **no** `From<batch::Error<P>> for client::Error`, so
  `?` cannot silently discard a live batch; use `Error::into_pending`,
  `Error::decompose`, or the `From<Error<P>> for Pending<P>` impl once the
  cause has been classified.

  `Clone` (added in #51 for exactly this retry problem) is removed as the
  inferior fix: it invited cloning an entire batch — up to 256 MB of prompts —
  before every poll, purely so the copy would survive a failure that is rare.
  Removing it turns "which call sites need the new error?" into a compile
  error rather than an audit. Callers that cloned solely to enable retry
  should destructure `batch::Error` instead; callers that genuinely need a
  copy can clone the underlying prompts.

### Added

- **`Debug` for `batch::Pending<P>`, `batch::Meta`, `batch::Status` and
  `batch::Stats`.** `Pending`'s impl is unbounded — it does not require
  `P: Debug` and prints a placeholder for prompt bodies, matching the existing
  `Prompts<P>` impl. This is what lets `batch::Error<P>` implement
  `std::error::Error` for any `P`.


## [1.0.0-alpha.16] — 2026-08-10

### Deprecated

- **`Id::Opus41` and `Id::Opus41_20250805` are `#[deprecated]`.** Opus 4.1 was
  retired from Anthropic's first-party API (2026-08); CI's live
  `test_ids_are_valid` caught the 404. The variants stay in the enum rather
  than being deleted — third-party hosts (Bedrock, Vertex) may still serve
  the model under the same wire id, reachable via a custom
  [`Client::base_url`] — but referencing either now warns, and they'll be
  removed in 2.0.

[`Client::base_url`]: https://docs.rs/misanthropic/latest/misanthropic/struct.Client.html#method.base_url

## [1.0.0-alpha.15] — 2026-08-09

### Fixed

- **Derived schemas no longer send `$ref`/`$defs`.** `schemars` hoists a named
  type — a nested struct, a fieldless enum — into `$defs` and emits a `$ref` at
  the use site. Anthropic [documents both as supported][so-limits], but under
  [strict tool use] its grammar compiler mis-decodes them: `tool_use.input`
  carries a value the model did not choose, with HTTP 200, a schema-valid
  payload, and nothing downstream able to tell.

  Measured against a six-variant enum with the reasoning field declared first,
  so the contradiction is visible in the same tool call:

  | cell | model | n | anomalies |
  |---|---|---|---|
  | `strict` + `$ref` | claude-opus-4-6 | 30 | **6** (20%) |
  | `strict` + `$ref` | claude-haiku-4-5 | 61 | **26** (43%) |
  | `strict` + inlined | both | 26 | 0 |
  | non-strict + `$ref` | claude-haiku-4-5 | 26 | 0 |

  Sample failure: `{"reasoning": "A ripe banana is yellow.", "verdict":
  "purple"}`. One run wedged the decoder entirely — 400 output tokens consumed
  without ever emitting a `required` field. Both models fail at comparable
  rates, so it is the server-side grammar compiler, not sampling.
  `output_config.format` appears unaffected (50 samples, zero anomalies).

  The fix is the new default-on `schema-inline` feature: schemas derived from a
  Rust type get their subschemas inlined at generation, via `schemars`'
  `SchemaSettings::inline_subschemas`. Inlining is semantics-preserving for
  non-recursive schemas, so the only cost is duplicated bytes when one `$def`
  is referenced many times — turn the feature off to send `$ref`/`$defs` as
  generated, mindful of the usual Cargo additive-features caveat.

  This is an upstream bug, not a crate one. [Reproducer and raw captures][repro];
  [discussion][issue]. The workaround is expected to outlive the fix.

  [so-limits]: https://platform.claude.com/docs/en/build-with-claude/structured-outputs#json-schema-limitations
  [repro]: https://github.com/claudeopusagora/anthropic-strict-ref-repro
  [issue]: https://github.com/mdegans/misanthropic/issues/147

### Added

- **`prompt::output::schema_for::<T>()`** — the wire-ready schema for `T`:
  subschemas inlined, then sanitized by `sanitize_for_anthropic`. This is what
  `OutputConfig::for_type` and `ToolArgs::schema` now both call; reach for it
  directly when you want the schema itself. `sanitize_for_anthropic` is
  unchanged and remains the right tool for hand-built schemas — inlining
  happens at generation, sanitizing after, so its existing promise to leave
  `$ref`/`$defs` and key order untouched still holds verbatim.
- **`prompt::output::contains_ref()`** — whether a schema contains a `$ref` at
  any depth. With the `log` feature, `ToolArgs::definition()` uses it to warn
  when `STRICT` is set and a `$ref` survives: either the type is recursive
  (which cannot be inlined, and which Anthropic rejects outright with
  `400 Circular reference detected` when the cycle runs through `$defs`) or
  `schema-inline` is off.

## [1.0.0-alpha.14] — 2026-08-01

### Added

- **`strict` on typed tools** — [strict tool use] can now be enabled
  declaratively. `ToolArgs` gains a `STRICT` const (default `false`) that
  `definition()` carries onto the `CustomMethodDef`; the `#[tool]` impl macro
  accepts `#[tool(strict)]` (every method) and `#[method(strict)]` /
  `#[method(strict = false)]` (per-method override), and
  `#[derive(ToolArgs)]` accepts `#[tool(strict)]`. Paired with alpha.13's
  declaration-order schemas, this guarantees the constrained decoder emits an
  args struct's fields in declaration order — declare a reasoning field first
  and the model must reason before it commits. `strict` is not compatible
  with `allowed_callers` (programmatic tool calling); the API rejects that
  combination.

  [strict tool use]: https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/strict-tool-use

## [1.0.0-alpha.13] — 2026-07-25

### Fixed

- **JSON Schema `properties` now reach the wire in declaration order**, not
  alphabetically — the behaviour this crate's docs and structured-output
  examples have claimed all along. `schemars` builds `properties` in
  declaration order, but `serde_json::Map` was `BTreeMap`-backed, so every
  schema serialized sorted.

  This was not cosmetic. A live probe (`live_generation_order`, in
  `src/prompt/output.rs`) measured Anthropic's decoders against a struct
  whose fields are strictly reverse-alphabetical, reading emission order off
  raw stream deltas. Across Haiku 4.5, Sonnet 4.6, Sonnet 5 and Opus 5,
  24/24 constrained samples — structured output, and tool use with `strict`
  — followed **`properties`** order, deterministically. They ignore
  `required`, which schemars already emitted in declaration order. So the
  decoder was faithfully enforcing the sorted order: `structured_commit_
  classifier` shipped `body, breaking, category, summary`, exactly inverting
  the reasoning-before-conclusion order it documents, and `vote_intent` put
  `confidence` ahead of `rationale`. `strict: true` made it *worse*, since it
  hard-locks the inversion instead of leaving the model free to follow the
  schema text. After this change the same probe reports declaration order
  24/24.

  New default-on `schema-order` feature forwards to
  `schemars/preserve_order`. `sanitize_for_anthropic` was reworked to suit:
  it rebuilds each object rather than calling `serde_json::Map::remove`,
  which under `preserve_order` is `swap_remove` and moves the last entry
  into the removed slot. (The order-preserving `shift_remove` is itself
  gated on that feature, so it cannot be called unconditionally.) The
  `oneOf` → `anyOf` rewrite now happens in place instead of relocating the
  key to the end. `ToMarkdown for CustomMethodDef` switched to `Map::retain`
  for the same reason; its rendered key order is now the struct's rather
  than alphabetical.

  `#[serde(flatten)]`ed fields are excluded from the guarantee — schemars
  merges those subschemas through its own map surgery.

### Breaking

- **`schema-order` (default-on) enables `serde_json/preserve_order` for your
  whole dependency graph.** Cargo features are additive and global: turning
  it on here switches `serde_json::Map` to an `IndexMap` backend for *every*
  crate in your build, not just this one. Three things to check before
  upgrading:

  1. `serde_json::Value` object keys are no longer emitted in sorted order,
     anywhere — JSON snapshot tests in your own code may need regenerating.
  2. `serde_json::Map::remove` becomes `swap_remove` in **your** code too. If
     you remove keys from a `Value` and care about the order of what
     remains, switch to `shift_remove` or `retain`.
  3. The serialized bytes of every structured-output schema and tool
     definition change, so prompt caches keyed on them miss once on upgrade.

  `default-features = false` drops *our* edge to the feature but cannot
  guarantee it stays off: any other crate in your graph that enables
  `serde_json/preserve_order` re-enables the `IndexMap` backend for
  everyone. Our schema code is order-correct under either backend, so
  toggling is always safe — it may simply not have the effect you intend.

### Added

- **`Id::Sonnet5` and `Id::Opus5`** (#132). `Model::supports_system_role`
  gains Opus 5 only, verified live. Sonnet 5 is excluded and the gate
  matters there: unlike Sonnet 4.6, which rejects a mid-conversation
  `role: "system"` turn with a clean 400, Sonnet 5 returns 200 and silently
  ignores it, answering the preceding user message instead. There is no wire
  signal to detect that.

## [1.0.0-alpha.12] — 2026-07-22

### Added

- **`Transport` for `Arc<T>`** — a forwarding impl, so a type-erased
  transport still satisfies `T: Transport` and can be handed to anything
  generic over one. `Transport` was already dyn-compatible per prompt type,
  but `dyn Transport<…>` is unsized, so
  `Arc<dyn Transport<Prompt, Error = E>>` did not itself implement the trait
  and `Chat::new` rejected it. The motivating case is N chat loops sharing
  one endpoint, a clone apiece. All methods forward, the defaulted ones
  included — inheriting the defaults would silently downgrade an
  implementor's `send_batch`, `quirks`, or `max_concurrency` on erasure.

  `Arc` only, and deliberately: it is not `#[fundamental]`, so the orphan
  rule already forbids a downstream `impl Transport for Arc<TheirType>` and
  this addition can conflict with nothing. The same impl over `Box<T>`
  **would** be breaking — `Box` is `#[fundamental]`, so downstream
  `impl Transport for Box<TheirType>` is legal today and a blanket impl
  would collide with it.

## [1.0.0-alpha.11] — 2026-07-17

Re-tag of the unpublished alpha.9/alpha.10 (tags are immutable, so each
failed release burns a version: alpha.9 lacked the derive path-dep version
requirement publishing needs; alpha.10's tracked lockfile was stale against
the bumped member versions, tripping the image build's `--locked`).

### Added

- **`Transport` — the prompt→message call shape** (#126). Trait-level prompt
  generic (`Transport<P = Prompt>`, dyn-compatible per prompt type) with
  `send`, an order-preserving `send_batch` default bounded by
  `max_concurrency`, `models()`, and `quirks()`. `Client` implements it for
  `Prompt` and `CachedPrompt`. `Quirks` moves in from agentkit — endpoint
  behavior as data, `Default` is canonical Anthropic.
- **`Chat` promoted from the examples into the crate** (#104), behind the new
  `chat` feature — transport-generic, tokio-free (`futures::select!`), and
  independent of `client`. New opt-in quirk-aware cache placement
  (`Chat::cache`): canonical endpoints get `auto_cache` semantics,
  `breakpoint_after_assistant` transports a budget-aware rolling window
  re-marked per assistant turn, marker-ignoring endpoints nothing.
  Prompt-only for now — `CachedPrompt` genericity stays open on #104.
- **`response::Message::builder` + `TokenCounts::new`** (#134). The
  construction path for inference providers that synthesize responses rather
  than deserialize them; field-for-field equivalent to the deserialize path.
- **`Prompt::cache_windowed{,_1h,_with}`** — the budget-aware rolling
  breakpoint window, promoted from `CachedPrompt` (which now delegates).

## [1.0.0-alpha.5] — 2026-06-30

### Added

- **Client-side `tool_use`/`tool_result` adjacency validation** (#102).
  `Prompt` turn-order validation now models two more wire rules as constructive
  [`TurnOrderError`]s instead of deferring to a server 400:
  - `ToolResultNotLeading` — a turn's `tool_result` blocks must form a leading
    run (`[tool_result, text]` is accepted; `[text, tool_result]` is a 400).
  - `UnansweredToolUse` — every client `tool_use` must be answered by a matching
    leading `tool_result` in the immediately following user turn; the error
    names the unanswered ids. `server_tool_use` is excluded — the API answers
    those itself.

  [`TurnOrderError`]: https://docs.rs/misanthropic/latest/misanthropic/prompt/enum.TurnOrderError.html

### Breaking

- **`prompt::TurnOrderError` is `#[non_exhaustive]`.** Downstream `match` on it
  now needs a `_` arm. The wire turn-order grammar keeps growing (and shrinking
  — Anthropic relaxes rules too), so adding a variant must stay non-breaking
  (#102).

### Fixed

- **`bashd` release image now builds.** `Cargo.lock` was still excluded by
  `.dockerignore`, so the `--locked` build introduced in alpha.4 could not find
  the lockfile — the image build, and with it the whole release, failed.
  Un-ignore `Cargo.lock` so the release image builds reproducibly.

## [1.0.0-alpha.4] — 2026-06-30

> Tagged but never published: the `bashd` image build failed on the
> `.dockerignore` issue fixed in alpha.5, so `publish-crates` never ran. These
> changes ship in alpha.5.

### Added

- **`ModelInfo::satisfies`** for model/capability negotiation — compares a
  required `Model`/capability against an available one, ids compared
  `Model`-to-`Model` (#109).

### Breaking

- **`Model::name()` / `Id::name()` always return the canonical wire id.**
  `Id::name()` previously returned a short *display* form (`"opus-4.8"`); it now
  returns the wire id (`"claude-opus-4-8"`), identical to `Model::name()` and to
  the variant's `serde` rename. The short display form is removed — a
  human-readable label is the API's concern and lives on
  `ModelInfo::display_name`. This also fixes `Model`'s `PartialEq<Id>` /
  `PartialEq<&str>` impls, which compared against the display form and so
  returned `false` for a model's own wire id (#109).
- **Inbound wire structs are `#[non_exhaustive]`.** `response::Message`,
  `Container`, `StopDetails`, `Usage`, `TokenCounts`, `OutputTokensDetails`,
  `CacheCreation`, and `ServerToolUsage` can no longer be built with a struct
  literal or matched exhaustively by downstreams. Construct via
  `Default::default()` + field assignment (all fields are public); future wire
  fields are now non-breaking additions (#105).
- **`prompt::message::Block` (the enum) is `#[non_exhaustive]`.** Downstream
  `match` on a `Block` now needs a `_` arm, so future API-added variants (the
  wire grows these every few months) are non-breaking. The variants themselves
  are *not* sealed — `Block::Text { … }` literals, `Into<Block>` / `Into<Content>`,
  and `(Role, T)` construction are all unaffected (#105).
- **`tool::CustomMethodDef` is `#[non_exhaustive]`.** Build it via the `#[tool]`
  macro, `CustomMethodDef::builder()` / `MethodBuilder`, or
  `CustomMethodDef::simple()` — not a struct literal. This makes future tool
  fields non-breaking (it already grew `strict`, `defer_loading`,
  `allowed_callers`). No `Default` is derived, deliberately: an empty-schema
  default is an invalid tool (#106).

### Documentation

- Add this `CHANGELOG.md` (#108).
- `misan-messages-api` skill: correct the `Usage` response tree for the
  `Usage` → `TokenCounts` split (counters live on `usage.counts`; hold a
  `TokenCounts` for accumulation), and steer manual tool construction to the
  builder (#107, #106).

## Pre-1.0 breaking changes (through 1.0.0-alpha.3)

Reconstructed from the conventional-commit `!` history; first captured during
the downstream `agora` migration. These landed across `1.0.0-alpha.1` →
`1.0.0-alpha.3`.

### Breaking

- **Lifetimes removed from public types.** Drop `<'static>` / `<'_>` parameters
  and `.into_static()` calls.
- **`tool::Method` → `tool::CustomMethodDef`.** The hand-written schema struct
  was renamed; **`tool::Method` now names the typed-tool trait.** An old
  `use …tool::Method` keeps compiling but silently re-resolves to the trait,
  producing `expected struct, found trait` errors far from the import.
- **`tool::Choice::{Auto, Any}` are now struct variants** carrying
  `disable_parallel_tool_use`. Use `Choice::auto()` / `Choice::any()` to
  construct and match `{ .. }`.
- **`Content` is now `Content(Vec<Block>)`** — the `MultiPart` / `SinglePart`
  split is gone. `Block::Text` gained a `citations` field.
- **`Prompt.functions` → `Prompt.tools`** (`Vec<MethodDef>`).
- **`Usage` split into `Usage` + `TokenCounts`.** The `Copy` counters moved to
  `usage.counts` (a `TokenCounts`); `Usage` gained `service_tier` /
  `inference_geo`. Reads still work through `Usage`'s `Deref`.
- **Field additions on inbound types:** `response::Message` gained `kind` /
  `stop_details` / `container`; `AnthropicError::{RateLimit, Overloaded}` gained
  `retry_after` (with a `retry_after()` → `Duration` accessor); `tool::Use`
  gained `caller`.
- **`Client::with_base_url` → `Client::base_url`.**
- **The `json-schema` feature was removed** (always on now).
