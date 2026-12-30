# `text_editor` tool — client-executed, filesystem-backed

The `text_editor` tool (`str_replace_based_edit_tool`, feature `text-editor` for
the typed `Command` + definition) is the sibling of [`memory`](MEMORY.md):
another **client-executed predefined tool**. Anthropic defines the schema (added
by versioned name via `TextEditor::latest()` — `text_editor_20250728`, the one
version current models take); the model emits an ordinary `tool_use` that *you* execute and
answer with a `tool::Result`.

`tool::text_editor::FsEditorBackend` (feature `text-editor-fs`, async on tokio)
is a ready-made filesystem backend, jailed to a working directory — any file
type (no extension allowlist, unlike the markdown-jailed memory backend):

```no_run
# async fn run(client: misanthropic::Client) -> Result<(), Box<dyn std::error::Error>> {
use misanthropic::{
    Id, Prompt,
    prompt::message::{Role, UserMessage},
    tool::{TextEditor, Tool, text_editor::FsEditorBackend},
};

let mut editor = FsEditorBackend::new("./workspace").await?; // jailed to dir

let mut chat = Prompt::default()
    .model(Id::Sonnet56)
    .add_tool(TextEditor::latest())                   // predefined, no schema
    .add_message((Role::User, "Fix the syntax error in primes.py."))?;

// Drive the tool loop: execute every editor `tool_use` locally and feed the
// result back, until a turn arrives with no tool call — that one is the answer.
let answer = loop {
    let message = client.message(&chat).await?;
    // Every call in the turn; empty unless it stopped for `tool_use`.
    let calls: Vec<_> = message.tool_uses().cloned().collect();
    if calls.is_empty() { break message }
    chat.push_message(message)?;
    let mut results = Vec::new();
    for call in calls {
        results.push(editor.call(call).await);        // typed dispatch
    }
    // All results in one user turn.
    chat.push_message(results.into_iter().collect::<UserMessage>())?;
};
println!("{}", answer.inner.content);
# Ok(())
# }
```

The model's `tool_use` input deserializes into a typed `text_editor::Command`
(`view`/`create`/`str_replace`/`insert`, plus an `Other` catch-all — e.g. the
`undo_edit` of an older version, dropped from `text_editor_20250728`, still
round-trips). `FsEditorBackend` handles dispatch for you; implement `Tool`
yourself to edit a different store. Optional truncation of large `view`s:
`FsEditorBackend::new(dir).await?.with_max_characters(10_000)` (also advertised
on the definition as `max_characters`). It follows no symbolic link below the
directory (`EditorError::Symlink`), which holds against the model, but not against
another program that writes there at the same moment, such as a shell you give the
model.

Like the memory backend, it drops into a `ToolBox`: the box installs the
predefined def and routes the bare `"str_replace_based_edit_tool"` `tool_use`
back to it, with no per-tool special-casing.

See the runnable example: `misanthropic/examples/text_editor.rs` (a one-shot,
bounded-loop bug fix that verifies the repair on disk).
