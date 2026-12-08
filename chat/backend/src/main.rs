//! The chat backend: holds one conversation with Claude and serves it to the
//! web frontend. Its main use is talking to an agent after its session, from
//! the agent's own saved prompt: `--load` the prompt (as the seed runner's
//! prompt log or the page's Save writes it) and the conversation picks up
//! where the agent left off, with its tools shown to it but answered by a
//! receipt, never run. See `chat/README.md`.

use std::{net::SocketAddr, num::NonZeroU32, path::PathBuf};

use clap::Parser;
use log::LevelFilter;

mod endpoints;
#[cfg(test)]
mod fake_anthropic;
mod load;
mod logger;
mod session;

use session::{parse_tool_choice, Options, Session, Settings};

/// Chat with Claude in the browser, or pick up an agent's saved prompt and
/// talk to it.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// The file holding the Anthropic API key. Read once at startup; the
    /// key is never taken from the environment.
    #[arg(long, value_name = "PATH", default_value = "api.key")]
    key_file: PathBuf,
    /// The address to serve the frontend's endpoints on.
    #[arg(long, default_value = "127.0.0.1:8079")]
    addr: SocketAddr,
    /// Send requests here instead of Anthropic (an Anthropic-compatible
    /// server, such as drama_llama's blallama).
    #[arg(long, value_name = "URL")]
    base_url: Option<String>,
    /// Pick up a saved prompt (the JSON of a misanthropic `Prompt`). It is
    /// refused unless it re-serializes to the bytes read, and, when named
    /// `<sha256>.json`, unless the bytes hash to that name.
    #[arg(long, value_name = "PATH")]
    load: Option<PathBuf>,
    /// Override the model the prompt names (announced in the banner). A
    /// fresh chat is on claude-haiku-5-5.
    #[arg(long)]
    model: Option<String>,
    /// Override the prompt's generation budget per request.
    #[arg(long)]
    max_tokens: Option<NonZeroU32>,
    /// Override the tool choice, keeping the tool definitions (so the
    /// prefix is unchanged): `auto` (call or prose), `any` (must call some
    /// tool), `none` (may not call), or `method:NAME`. A loaded prompt with
    /// tools defaults to `none`. Under `auto`, server tools (web_search,
    /// web_fetch) run on Anthropic's side; client tools are answered with a
    /// receipt, never run.
    #[arg(long, value_parser = parse_tool_choice, value_name = "auto|any|none|method:NAME")]
    tool_choice: Option<misanthropic::tool::Choice>,
    /// Strip the loaded prompt's tools and tool choice: a prose-only
    /// conversation, on a prefix that differs from what was recorded.
    #[arg(long)]
    clear_tools: bool,
    /// Show the last N messages of a loaded prompt. Mind the count: an
    /// Agora agent's private memory rides in its opening message.
    #[arg(long, value_name = "N", default_value_t = 1)]
    recap: usize,
    /// Cap consecutive tool-call rounds within one message.
    #[arg(long, value_name = "N", default_value_t = 8)]
    max_tool_calls: usize,
    /// Save the prompt as `BASE.<timestamp>.json` after every exchange,
    /// overwriting it each time, ready to `--load` again. BASE defaults to
    /// the loaded file's name minus `.json` (or `chat`), in the current
    /// directory.
    #[arg(long, value_name = "BASE", num_args = 0..=1)]
    dump: Option<Option<PathBuf>>,
    /// Let the page show the system prompt (a toggle, off at first).
    #[arg(long)]
    show_system: bool,
    /// Show thinking from the start (a toggle either way).
    #[arg(long)]
    show_thinking: bool,
    /// Show tool calls and results from the start (a toggle either way).
    #[arg(long)]
    print_tool_calls: bool,
    /// This program's log level. Its lines hold counts, sizes, models and
    /// stop reasons, never conversation content.
    #[arg(long, default_value = "info")]
    log_level: LevelFilter,
    /// Also log conversation content: each message, and every request
    /// body (misanthropic's debug lines). Off by default; a loaded prompt
    /// can hold an agent's private memory.
    #[arg(long)]
    log_content: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    logger::init(cli.log_level, cli.log_content);

    let settings = Settings {
        options: Options {
            model: cli.model.clone(),
            max_tokens: cli.max_tokens,
            tool_choice: cli.tool_choice.clone(),
            clear_tools: cli.clear_tools,
        },
        recap: cli.recap,
        max_tool_calls: cli.max_tool_calls,
        display: model::view::Display {
            system_allowed: cli.show_system,
            thinking: cli.show_thinking,
            tool_calls: cli.print_tool_calls,
        },
    };
    let session = match &cli.load {
        Some(path) => {
            let prompt = load::read(path)
                .await
                .map_err(|e| format!("--load {}: {e}", path.display()))?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            Session::loaded(prompt, name, vec![], settings)?
        }
        None => Session::fresh(settings),
    };

    // Trimmed in place, so the one buffer holding the key is the one that
    // is zeroized when the client drops it.
    let mut key = tokio::fs::read_to_string(&cli.key_file)
        .await
        .map_err(|e| format!("--key-file {}: {e}", cli.key_file.display()))?;
    key.truncate(key.trim_end().len());
    let mut client = misanthropic::Client::new(key)
        .map_err(|e| format!("--key-file {}: {e}", cli.key_file.display()))?;
    if let Some(url) = &cli.base_url {
        client = client.base_url(url.as_str())?;
    }

    let dump = match cli.dump.clone() {
        Some(base) => endpoints::Dump::On(base),
        None => endpoints::Dump::Off,
    };
    let (state, worker) =
        endpoints::state(session, client, dump, cli.log_content);
    {
        let view = state.banner().await;
        log::info!(
            "{} on {} ({} messages, {} tools, tool choice {}){}",
            view.source.as_deref().unwrap_or("fresh chat"),
            view.model,
            view.messages,
            view.tools,
            view.tool_choice,
            view.dump
                .as_deref()
                .map(|d| format!(", saving to {d}"))
                .unwrap_or_default(),
        );
        for note in &view.notes {
            log::info!("note: {note}");
        }
    }
    tokio::spawn(worker.run());

    let listener = tokio::net::TcpListener::bind(cli.addr).await?;
    log::info!("serving on http://{}", listener.local_addr()?);
    axum::serve(listener, endpoints::app(state)).await?;
    Ok(())
}
