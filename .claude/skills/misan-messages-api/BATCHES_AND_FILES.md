# Batches, files and Agent Skills

The Files and Skills endpoints need no beta flag.

## Message Batches — half price, within 24 hours

`Client::batch` submits any number of prompts at once, under generated ids
(`tagged_batch([("order_42", prompt), …])` to choose them: 1 to 64 letters,
digits, `-` or `_`, each once); `batch_poll` turns the `Pending` batch into a
`Ready` one with a result per prompt. The other methods take a batch by its
id (a `BatchId` or a string) or by what has one (`&Pending`, `&Ready`,
`&Meta`):

```rust,no_run
use futures::TryStreamExt;
use misanthropic::{Client, Prompt, batch::{Batch, BatchResult}};

# async fn example(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let mut pending = client.batch(["Hi!", "Hello?"].map(Prompt::user)).await?;

// client.batch_cancel(&pending).await?;    // keep polling: it still has to end

let ready = loop {
    // Sleep between polls, as your runtime does it. On `Err`, the
    // `batch::Error` hands `pending` back: don't drop it. Poll again if its
    // `client_error.is_retryable()`; any other error comes back every time.
    match client.batch_poll(pending).await? {
        Batch::Ready(ready) => break ready,
        Batch::Pending(still) => pending = still,
    }
};
for (_id, prompt, result) in &ready {
    match result {
        // Check `message.disposition()` as for any other response: a refusal
        // or a clipped reply is an `Ok` too, and so is one with a block newer
        // than this crate (`message.has_unknown()`).
        BatchResult::Ok(message) => {
            println!("{} -> {message}", prompt.messages[0]);
        }
        BatchResult::Error(error) => eprintln!("{error}"),
        // Not run, so not billed. Resubmit.
        BatchResult::Canceled | BatchResult::Expired => {}
        // A type newer than this crate, raw: save it, it was paid for.
        BatchResult::Other(value) => eprintln!("{value}"),
        // Over `Client::buffer_limit` (512 MiB for each result), so not kept.
        // Set a higher one and get it with `client.batch_results(&ready)`.
        BatchResult::TooLong { limit, .. } => eprintln!("over {limit} bytes"),
        other => eprintln!("{other:?}"),    // #[non_exhaustive]
    }
}
// Deleting is for good. `iter_missing` are the prompts whose result did not
// come through or was `TooLong`, `iter_unknown` those whose result wasn't
// understood.
if ready.iter_missing().next().is_none() && ready.iter_unknown().next().is_none() {
    client.batch_delete(&ready).await?;
}

// Every batch in the workspace, newest first, fetched page by page.
let mut batches = client.batches();
while let Some(meta) = batches.try_next().await? {
    println!("{}: {:?}", meta.id, meta.status);
}
# Ok(())
# }
```

If the process may restart meanwhile, save the `Pending` batch with `serde`: it
has all that polling needs. `Pending::new(prompts, client.batch_meta(id).await?)`
rebuilds one from its parts. `Client::batch_results(id)` gets the results without the prompts, for 29
days after the batch was made.

## Files — upload once, refer by id

`Client::upload_file` takes a `(name, data)` pair or a `files::Upload`
(`media_type`, `expires_in`, `from_path`) and returns a `files::File`. That
converts to a `Block` by its media type (document, image, or
`container_upload` for the code execution tool), to a `DocumentSource` or an
`Image`, and to the `FileId` the other endpoints take: `file`,
`download_file` (generated files only), `delete_file`. `files()` streams every
file.

```rust,no_run
use misanthropic::{
    Client, Prompt,
    prompt::message::{Block, Role},
};

# async fn example(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let facts = client.upload_file(("facts.txt", "The sky is purple.")).await?;
let prompt = Prompt::default().add_message((
    Role::User,
    [
        Block::document_with_citations(&facts),
        "What color is the sky?".into(),
    ],
))?;
println!("{}", client.message(&prompt).await?);
client.delete_file(&facts).await?;
# Ok(())
# }
```

## Agent Skills — upload one, then load it

A skill is a directory with a `SKILL.md` (YAML frontmatter with `name` and
`description`, then instructions). `Client::create_skill` takes
`skills::Files`: `from_dir`, `(path, data)` pairs, or a zip. The
`skills::SkillInfo` it returns goes straight into `Prompt::container`, beside
the `code_execution` tool.

`from_dir` returns an error, naming the path, for a hidden file or directory
(`.env`, `.git`), a symbolic link, or more than 30 MB: anyone with a key to the
workspace can read an upload, so nothing goes up by accident or is left out in
silence. Add a hidden file the skill does need with `.file(path, data)`.

```rust,no_run
use misanthropic::{
    Client, Prompt, prompt::Skill, skills::Files, tool::ServerMethodDef,
};

# async fn example(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let skill = client.create_skill(Files::from_dir("brand-voice")?).await?;
let prompt = Prompt::user("Write our launch announcement.")
    .add_tool(ServerMethodDef::code_execution())
    .container(&skill); // its latest version, whatever that is by then
println!("{}", client.message(&prompt).await?);

// A new version is the whole directory again, not a delta. Pin one in
// production; anyone with a key to the workspace can upload another.
let files = Files::from_dir("brand-voice")?;
let version = client.create_skill_version(&skill, files).await?;
let prompt = prompt.container(Skill::custom(&skill).version(&version));

client.delete_skill(&skill).await?; // and every version of it
# Ok(())
# }
```

Also: `skills()` (every skill, Anthropic's too), `skills_from(source)`,
`skill`, `skill_versions`, `skill_version(&skill, "latest")`,
`download_skill_version` (a zip) and `delete_skill_version`. Anthropic's own
skills (`Skill::anthropic("xlsx")`) are pinned by date (`20251013`), not by the
version id the list gives.
