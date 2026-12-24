//! Example: **compaction on demand** — a chat that swaps its history for a
//! summary the API writes, once it grows past a limit, and carries on.
//!
//! A [`Compaction`] request sends the conversation as it stands and gets a
//! signed [`Block::Compaction`] back instead of a reply. From then on the
//! block goes first, in place of the messages it summarizes. The limit here
//! is far too low for real use, so that a short chat compacts.
//!
//! To have the API compact by itself, within an ordinary request, use the
//! [`Compact`] edit instead.
//!
//! ```sh
//! cargo run --features client --example compaction
//! ```
//!
//! [`Compaction`]: misanthropic::prompt::Compaction
//! [`Block::Compaction`]: misanthropic::prompt::message::Block::Compaction
//! [`Compact`]: misanthropic::prompt::Compact

mod utils;

use clap::Parser;
use misanthropic::{
    Client, Id, Prompt,
    beta::Beta,
    prompt::{Compaction, message::Role},
    response::StopReason,
};

#[derive(Parser, Debug)]
#[command(version, about = "A chat that compacts itself on demand.")]
struct Args {
    #[command(flatten)]
    common: utils::CommonArgs,

    /// Compact once a turn's input and output pass this many tokens.
    #[arg(long, default_value_t = 200)]
    limit: u64,

    /// What to say, one turn each.
    #[arg(default_values_t = [
        "I'm building a recipe app. Name its three main entities.".to_string(),
        "Suggest five field names for the first one.".to_string(),
        "Now do the same for the second.".to_string(),
    ])]
    lines: Vec<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args = Args::parse();
    utils::log_init(args.common.verbose);

    // The flag is for the compaction request and for every request that
    // carries the block it returns.
    let client = Client::new(utils::api_key()?)?.beta(Beta::CompactOnDemand);
    let mut chat = args
        .common
        .configure(Prompt::default().model(Id::Haiku55).system("Be brief."));

    for line in args.lines {
        println!("\n## {line}\n");
        chat.push_message((Role::User, line))?;
        let reply = client.message(&chat).await?;
        println!("{reply}");

        let size = reply.usage.input_tokens + reply.usage.output_tokens;
        chat.push_message(reply)?;
        if size < args.limit {
            continue;
        }

        let ask = chat.clone().compaction(Compaction::summarize());
        let summary = client.message(&ask).await?;
        // Without a summary (clipped, refused, …) the history stays.
        if !matches!(summary.stop_reason, Some(StopReason::Compaction)) {
            println!("\n(no summary: {:?})", summary.stop_reason);
            continue;
        }
        println!(
            "\n(compacted {size} tokens for {})\n{}",
            summary.usage.billed().output_tokens,
            summary.inner.content.compaction_summary().unwrap_or(""),
        );
        chat.messages = vec![summary.into()];
    }

    Ok(())
}
