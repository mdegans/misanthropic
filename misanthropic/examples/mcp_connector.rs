//! Example: the **MCP connector** ([`McpServer`], [`McpToolset`]). The API
//! connects to a remote MCP server and calls its tools itself; the
//! [`McpToolUse`] calls and their [`McpToolResult`]s come back in the
//! response, and there is nothing for you to run.
//!
//! The default server is DeepWiki's, which is public and needs no token.
//!
//! ```sh
//! cargo run --features client --example mcp_connector -- \
//!     "What are the documentation topics of the GitHub repository serde-rs/serde?"
//! ```
//!
//! [`McpServer`]: misanthropic::tool::McpServer
//! [`McpToolset`]: misanthropic::tool::McpToolset
//! [`McpToolUse`]: misanthropic::prompt::message::Block::McpToolUse
//! [`McpToolResult`]: misanthropic::prompt::message::Block::McpToolResult

mod utils;

use clap::Parser;
use misanthropic::{
    Beta, Client, Id, Prompt,
    prompt::message::Block,
    response::StopReason,
    tool::{McpServer, McpToolset},
};

/// Demonstrate the MCP connector.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    #[command(flatten)]
    common: utils::CommonArgs,

    /// The MCP server's URL. If it needs a token, set `MCP_TOKEN`.
    #[arg(long, default_value = "https://mcp.deepwiki.com/mcp")]
    server: String,

    /// The question to answer with the server's tools.
    question: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();
    utils::log_init(cli.common.verbose);
    let client = Client::new(utils::api_key()?)?.beta(Beta::McpClient20261121);

    let question = cli.question.unwrap_or_else(|| {
        "What are the documentation topics of the GitHub repository \
         serde-rs/serde?"
            .into()
    });

    let mut server = McpServer::new("remote", cli.server);
    if let Ok(token) = std::env::var("MCP_TOKEN") {
        server = server.authorization_token(token);
    }

    let mut prompt = cli
        .common
        .configure(Prompt::user(question).model(Id::Haiku45))
        .add_mcp_server(server)
        .add_tool(McpToolset::new("remote"));

    // Resume on `pause_turn`; otherwise the turn is done.
    let answer = loop {
        let response = client.message(&prompt).await?;

        for block in response.inner.content.iter() {
            if let Block::McpToolUse {
                call, server_name, ..
            } = block
            {
                eprintln!("[{server_name}: {}({})]", call.name, call.input);
            }
        }

        if matches!(response.stop_reason, Some(StopReason::PauseTurn)) {
            prompt.push_message(response)?;
            continue;
        }

        break response;
    };

    println!("{}", answer.inner.content);

    Ok(())
}
