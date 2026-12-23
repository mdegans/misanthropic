//! Example: a [message thread] ([`Prompt::on_thread`]). The API keeps the
//! conversation for a few minutes, so each turn uploads only what is new.
//! The [`Prompt`] stays the full conversation, and is replayed when the API
//! no longer has the thread.
//!
//! ```sh
//! cargo run --features client --example message_threads
//! ```
//!
//! [message thread]: <https://platform.claude.com/docs/en/build-with-claude/message-threads>
//! [`Prompt`]: misanthropic::Prompt
//! [`Prompt::on_thread`]: misanthropic::Prompt::on_thread

mod utils;

use clap::Parser;
use misanthropic::{Beta, Client, Id, Prompt, prompt::message::Role};

/// Hold a short conversation on a message thread.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// What to say, one turn each.
    #[arg(default_values_t = [
        "My favourite fruit is the plum.".to_string(),
        "Name a dish I would like.".to_string(),
        "And a drink to go with it?".to_string(),
    ])]
    lines: Vec<String>,
    #[command(flatten)]
    common: utils::CommonArgs,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();
    utils::log_init(cli.common.verbose);

    let client = Client::new(utils::api_key()?)?.beta(Beta::MessageThreads);

    // A thread fixes its cache setting, so ask for caching from the start.
    let mut prompt = cli
        .common
        .configure(Prompt::default().model(Id::Haiku45))
        .system("Answer in one short sentence.")
        .auto_cache()?;
    let mut thread = None;

    for line in cli.lines {
        println!("> {line}");
        prompt.push_message((Role::User, line))?;

        let request = prompt.on_thread(thread);
        println!("  ({} message(s) sent)", request.messages.len());

        let reply = match client.message(request).await {
            Err(e) if e.thread_lost() => {
                println!("  (thread lost: sending everything)");
                client.message(prompt.on_thread(None)).await?
            }
            reply => reply?,
        };
        println!("{reply}\n");

        thread = reply.thread();
        prompt.push_message(reply)?;
    }

    Ok(())
}
