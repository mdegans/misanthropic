//! Example: the **Files API** — upload a file with [`Client::upload_file`],
//! ask a question about it with citations, then delete it. The message holds
//! only the file's id, so the same upload can serve any number of requests.
//!
//! ```sh
//! cargo run --features client --example files
//!
//! # Your own file (plain text, a PDF or an image) and question:
//! cargo run --features client --example files -- \
//!     --path report.pdf "What does the report conclude?"
//! ```
//!
//! [`Client::upload_file`]: misanthropic::Client::upload_file

mod utils;

use std::{path::PathBuf, time::Duration};

use clap::Parser;
use misanthropic::{
    Client, Id, Prompt,
    files::Upload,
    prompt::message::{Block, Role},
};

/// Ask a question about an uploaded file.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    #[command(flatten)]
    common: utils::CommonArgs,

    /// The file to upload; a few facts about a made-up planet by default.
    #[arg(long)]
    path: Option<PathBuf>,

    /// The question to ask about it.
    #[arg(default_value = "What colors are the sky and the ground?")]
    question: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();
    utils::log_init(cli.common.verbose);
    let client = Client::new(utils::api_key()?)?;

    let upload = match cli.path {
        Some(path) => Upload::from_path(path)?,
        None => Upload::new(
            "zorblax.txt",
            "The sky on planet Zorblax is purple. \
             The ground on planet Zorblax is orange.",
        ),
    };
    // It expires in an hour, should we fail to delete it.
    let hour = Duration::from_secs(60 * 60);
    let file = client.upload_file(upload.expires_in(hour)).await?;
    eprintln!("[uploaded {} as {}]", file.filename, file.id);

    // `Block::from(&file)` picks the block for the file's media type; a
    // document can also be asked to cite its text.
    let block = match Block::from(&file) {
        Block::Document { source, .. } => {
            Block::document_with_citations(source)
        }
        other => other,
    };
    let prompt = cli
        .common
        .configure(Prompt::default().model(Id::Haiku45))
        .add_message((Role::User, [block, cli.question.into()]))?;
    let answer = client.message(&prompt).await;

    // Delete the file before looking at whether the question worked.
    client.delete_file(&file).await?;
    let answer = answer?;

    println!("{answer}");
    for block in answer.inner.content.iter() {
        if let Block::Text {
            citations: Some(citations),
            ..
        } = block
        {
            citations
                .iter()
                .filter_map(|citation| citation.cited_text())
                .for_each(|text| println!("  > {}", text.trim()));
        }
    }

    Ok(())
}
