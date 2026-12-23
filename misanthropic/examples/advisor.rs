//! Example: the [`Advisor`] tool. A small, fast model does the work, and asks
//! a more capable one for direction mid-turn. The advice comes back in the
//! same response, as a [`Block::AdvisorToolResult`], and is billed at the
//! advisor's own rates in [`Usage::iterations`].
//!
//! ```sh
//! cargo run --features client --example advisor -- \
//!     "Design a rate limiter for a multi-tenant API. Keep it brief."
//! ```
//!
//! [`Block::AdvisorToolResult`]: misanthropic::prompt::message::Block::AdvisorToolResult
//! [`Usage::iterations`]: misanthropic::response::Usage::iterations

mod utils;

use clap::Parser;
use misanthropic::{
    Beta, Client, Id, Prompt,
    prompt::message::{Block, Role},
    response::StopReason,
    tool::Advisor,
};

/// Demonstrate the advisor tool.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    #[command(flatten)]
    common: utils::CommonArgs,

    /// The task.
    task: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();
    utils::log_init(cli.common.verbose);
    let client = Client::new(utils::api_key()?)?.beta(Beta::AdvisorTool);

    let task = cli.task.unwrap_or_else(|| {
        "Consult the advisor, then outline a worker pool in Rust with \
         graceful shutdown. Keep it brief."
            .to_string()
    });

    // Opus 4.8 advises in the open; later models' advice is encrypted.
    let mut prompt = cli
        .common
        .configure(Prompt::default().model(Id::Haiku45))
        .add_message((Role::User, task))?
        .add_tool(Advisor::new(Id::Opus48).max_uses(2).max_tokens(2048));

    // A turn can pause on a consultation; send it back to go on.
    loop {
        let response = client.message(&prompt).await?;

        for block in response.inner.content.iter() {
            match block {
                Block::AdvisorToolResult { content, .. } => {
                    let advice = content.text().unwrap_or("[not readable]");
                    println!("--- advice ---\n{advice}\n--------------");
                }
                block => println!("{block}"),
            }
        }
        for step in response.usage.iterations.iter().flatten() {
            eprintln!(
                "[{:?}: {} in, {} out]",
                step.kind, step.input_tokens, step.output_tokens
            );
        }

        if !matches!(response.stop_reason, Some(StopReason::PauseTurn)) {
            return Ok(());
        }
        prompt.push_message(response)?;
    }
}
