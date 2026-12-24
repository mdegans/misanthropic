//! Example: the **Skills API** — upload an Agent Skill with
//! [`Client::create_skill`], let the model use it in the code execution
//! container, then delete it.
//!
//! ```sh
//! cargo run --features client --example skills
//!
//! # Your own skill (a directory with a `SKILL.md`) and task:
//! cargo run --features client --example skills -- \
//!     --dir .claude/skills/brand-voice "Write a tagline for our crate."
//! ```
//!
//! [`Client::create_skill`]: misanthropic::Client::create_skill

mod utils;

use std::path::PathBuf;

use clap::Parser;
use misanthropic::{
    Client, Id, Prompt, prompt::message::Block, skills::Files,
    tool::ServerMethodDef,
};

/// A made-up skill, for when no `--dir` is given.
const SKILL_MD: &str = "\
---
name: zorblax-greeting
description: How to greet the people of planet Zorblax. Use for any greeting \
sent there.
---

# Greeting Zorblax

Open with \"florp\", mention the purple sky, and close with \"glorp\".
";

/// Give the model a skill and a task for it.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    #[command(flatten)]
    common: utils::CommonArgs,

    /// The skill's directory; a made-up skill by default. One with a hidden
    /// file in it (`.env`, `.git`) is refused, not uploaded.
    #[arg(long)]
    dir: Option<PathBuf>,

    /// What to ask for.
    #[arg(default_value = "Write a two-line greeting to planet Zorblax.")]
    task: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();
    utils::log_init(cli.common.verbose);
    let client = Client::new(utils::api_key()?)?;

    let files = match cli.dir {
        Some(dir) => Files::from_dir(dir)?,
        None => Files::from(("SKILL.md", SKILL_MD)),
    };
    let skill = client.create_skill(files).await?;
    eprintln!("[uploaded {} as {}]", skill.display_name, skill.id);

    let prompt = cli
        .common
        .configure(Prompt::user(cli.task).model(Id::Haiku45))
        .add_tool(ServerMethodDef::code_execution())
        .container(&skill);
    let answer = client.message(&prompt).await;

    // Delete the skill, and every version of it, before looking at whether
    // the request worked.
    client.delete_skill(&skill).await?;

    // The model reads the skill from the container before it answers.
    for block in answer?.inner.content.iter() {
        match block {
            Block::Text { text, .. } => println!("{text}"),
            Block::ServerToolUse { call } => eprintln!("[{}]", call.input),
            _ => {}
        }
    }

    Ok(())
}
