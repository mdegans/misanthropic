//! The chat backend: holds one conversation with Claude and serves it to the
//! web frontend. Its main use is talking to an agent after its session, from
//! the agent's own saved prompt: `--load` the prompt (as an agent runner's
//! prompt log or the page's Save writes it) and the conversation picks up
//! where the agent left off, with its tools shown to it but answered by a
//! receipt, never run. See `chat/README.md`.

use std::{
    net::{IpAddr, SocketAddr},
    num::NonZeroU32,
    path::PathBuf,
};

use axum::http::{HeaderValue, Uri};
use clap::Parser;
use log::LevelFilter;

mod endpoints;
#[cfg(test)]
mod fake_anthropic;
mod guard;
mod load;
mod logger;
mod session;

use session::{parse_tool_choice, Options, Session, Settings};

/// Where requests go unless `--base-url` says otherwise.
const ANTHROPIC: &str = "https://api.anthropic.com";

/// Chat with Claude in the browser, or pick up an agent's saved prompt and
/// talk to it.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// The file holding the Anthropic API key (default `api.key`). Read
    /// once at startup; the key is never taken from the environment. Not
    /// needed with a loopback `--base-url` (a local server takes none).
    #[arg(long, value_name = "PATH")]
    key_file: Option<PathBuf>,
    /// The address to serve the frontend's endpoints on. Loopback only,
    /// unless `--allow-non-loopback`.
    #[arg(long, default_value = "127.0.0.1:8079")]
    addr: SocketAddr,
    /// Serve on a non-loopback `--addr`. Anyone who can reach it can read
    /// the whole prompt and talk as you; there is no authentication.
    #[arg(long)]
    allow_non_loopback: bool,
    /// An origin the frontend is served from, granted by CORS. Repeat for
    /// more. Defaults to the frontend's `dx serve --port 8080` origins.
    #[arg(long, value_name = "ORIGIN", default_values_t = guard::DEFAULT_ORIGINS.map(String::from))]
    allow_origin: Vec<String>,
    /// Send requests here instead of Anthropic (an Anthropic-compatible
    /// server, such as drama_llama's blallama). Must be https unless it is
    /// on this machine: the API key goes with every request.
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
    /// Override the tool choice, keeping the tool definitions in the
    /// prompt as recorded: `auto` (call or prose), `any` (must call some
    /// tool), `none` (may not call), or `method:NAME`. A loaded prompt with
    /// tools defaults to `none`. A changed tool choice is a new cache
    /// prefix for Anthropic, so the first request writes the cache afresh.
    /// Under `auto`, server tools (web_search, web_fetch) run on
    /// Anthropic's side; client tools are answered with a receipt, never
    /// run.
    #[arg(long, value_parser = parse_tool_choice, value_name = "auto|any|none|method:NAME")]
    tool_choice: Option<misanthropic::tool::Choice>,
    /// Strip the loaded prompt's tools, MCP servers and tool choice: a prose-only
    /// conversation, on a prefix that differs from what was recorded.
    #[arg(long)]
    clear_tools: bool,
    /// Show the last N messages of a loaded prompt. The opening message is
    /// never shown unless `--show-opening`: an Agora agent's private
    /// memory rides in it.
    #[arg(long, value_name = "N", default_value_t = 1)]
    recap: usize,
    /// Let `--recap` reach a loaded prompt's opening message.
    #[arg(long)]
    show_opening: bool,
    /// Cap consecutive tool-call rounds within one message.
    #[arg(long, value_name = "N", default_value_t = 8)]
    max_tool_calls: usize,
    /// Save the prompt as `BASE.<timestamp>.json` (readable by you only)
    /// after every exchange, overwriting it each time, ready to `--load`
    /// again. BASE defaults to the loaded file's name minus `.json` (or
    /// `chat`), in the current directory. The tokens of MCP servers are left
    /// out.
    #[arg(long, value_name = "BASE", num_args = 0..=1)]
    dump: Option<Option<PathBuf>>,
    /// Let the page show the system prompt (a toggle, off at first).
    #[arg(long)]
    show_system: bool,
    /// Send thinking to the page (shown, with a toggle). Without it, none
    /// is sent; it is kept in the transcript either way.
    #[arg(long)]
    show_thinking: bool,
    /// Send tool calls and results to the page (shown, with a toggle).
    /// Without it, none are sent; they are answered and kept either way.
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

/// Where requests go, checked: https anywhere, plain http only on this
/// machine. Returns the URL and whether it is on this machine.
fn check_base_url(url: &str) -> Result<(String, bool), String> {
    let uri: Uri = url
        .parse()
        .map_err(|e| format!("--base-url {url:?}: {e}"))?;
    let host = uri
        .host()
        .ok_or_else(|| format!("--base-url {url:?} names no host"))?;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let local = bare.eq_ignore_ascii_case("localhost")
        || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    match uri.scheme_str() {
        Some("https") => Ok((url.to_string(), local)),
        Some("http") if local => Ok((url.to_string(), true)),
        _ => Err(format!(
            "--base-url {url:?}: the API key goes with every request, so \
             the URL must be https, or http on this machine (localhost, \
             127.0.0.1, [::1])"
        )),
    }
}

/// Refuse to run where text would not reach the API as typed or recorded.
/// misanthropic's `langsan` feature rewrites strings on construction and
/// read (scripts outside its allow-list, such as Arabic, Devanagari, Hebrew
/// and Thai, are dropped), and Cargo turns it
/// on for this program whenever it is built beside the rest of the
/// workspace (`cargo build` at the root, or `--all-features`).
fn check_text_survives() -> Result<(), String> {
    match load::text_survives() {
        true => Ok(()),
        false => Err("this build rewrites text (misanthropic's `langsan` \
                      feature is on, by feature unification with the rest \
                      of the workspace): what you type, what is loaded and \
                      what the model says would be altered silently. Build \
                      and run the backend alone: `cargo run -p chat-backend \
                      -- …`"
            .into()),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    logger::init(cli.log_level, cli.log_content);
    check_text_survives()?;

    if !cli.addr.ip().is_loopback() && !cli.allow_non_loopback {
        return Err(format!(
            "--addr {}: not a loopback address. Anyone who can reach it \
             could read the whole prompt and talk as you; there is no \
             authentication. Pass --allow-non-loopback to do it anyway.",
            cli.addr
        )
        .into());
    }
    let origins: Vec<HeaderValue> = cli
        .allow_origin
        .iter()
        .map(|origin| {
            HeaderValue::from_str(origin)
                .map_err(|e| format!("--allow-origin {origin:?}: {e}"))
        })
        .collect::<Result<_, _>>()?;

    let endpoint = match &cli.base_url {
        Some(url) => Some(check_base_url(url)?),
        None => None,
    };
    let local_endpoint = endpoint.as_ref().is_some_and(|(_, local)| *local);
    if let Some((url, _)) = &endpoint {
        log::warn!("requests go to {url}, not to {ANTHROPIC}");
    }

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
        show_opening: cli.show_opening,
        endpoint: endpoint.as_ref().map(|(url, _)| url.clone()),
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

    let key = match (&cli.key_file, local_endpoint) {
        (Some(path), _) => Some(path.clone()),
        // A local server needs no key; a placeholder is sent instead.
        (None, true) => None,
        (None, false) => Some(PathBuf::from("api.key")),
    };
    let key = match key {
        Some(path) => {
            // Trimmed in place, so the one buffer holding the key is the
            // one that is zeroized when the client drops it.
            let mut key = tokio::fs::read_to_string(&path)
                .await
                .map_err(|e| format!("--key-file {}: {e}", path.display()))?;
            key.truncate(key.trim_end().len());
            key
        }
        None => {
            log::info!(
                "no --key-file: sending a placeholder key to the local server"
            );
            "x".repeat(108)
        }
    };
    let mut client = misanthropic::Client::new(key)
        .map_err(|e| format!("the API key: {e}"))?;
    if let Some((url, _)) = &endpoint {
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
    let bound = listener.local_addr()?;
    log::info!(
        "serving on http://{bound}, for pages from {}",
        cli.allow_origin.join(", ")
    );
    let app = endpoints::app(state, guard::Guard::new(bound), &origins);
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_urls_must_be_https_or_local() {
        assert_eq!(
            check_base_url("https://example.com").unwrap(),
            ("https://example.com".into(), false)
        );
        assert!(check_base_url("http://127.0.0.1:11436").unwrap().1);
        assert!(check_base_url("http://localhost:11436").unwrap().1);
        assert!(check_base_url("http://[::1]:11436").unwrap().1);
        let refused = check_base_url("http://example.com").unwrap_err();
        assert!(refused.contains("https"), "{refused}");
        assert!(check_base_url("ftp://127.0.0.1").is_err());
    }

    /// The shipping build (`cargo test -p chat-backend`, which `just test`
    /// and CI run with `CHAT_BACKEND_STRICT=1`) must not rewrite text; a
    /// build that does refuses to start.
    #[test]
    fn the_shipping_build_keeps_text_or_refuses_to_start() {
        let strict =
            std::env::var("CHAT_BACKEND_STRICT").is_ok_and(|v| v == "1");
        match check_text_survives() {
            Ok(()) => {}
            Err(why) => {
                assert!(!strict, "the shipping build rewrites text: {why}");
                assert!(why.contains("langsan"), "{why}");
                assert!(why.contains("cargo run -p chat-backend"), "{why}");
            }
        }
    }
}
