# Server tools — Anthropic runs them

Added by versioned name, with no schema of your own. The calls and their result
blocks arrive in the response, and you never run anything: `web_search`,
`web_fetch`, `code_execution`, tool search, the advisor, and the MCP connector.
A long one can pause the turn (`StopReason::PauseTurn`): push the reply and send
the prompt again to go on.

## Web search and fetch

The web tools' `default()` is the basic version, which every model takes.
`latest()` adds dynamic filtering: the model searches from code, so only what
the code prints costs tokens (Claude 4.6 and later; no beta header). Their
result blocks then carry a code-execution `caller`, and the code's own result
is a `CodeExecutionResultContent::Encrypted`; resend them as they came.

```
use misanthropic::{Prompt, tool::{AllowedCaller, ResponseInclusion, WebFetch, WebSearch}};

let prompt = Prompt::default()
    .add_tool(WebSearch::default().max_uses(3).allowed_domains(["docs.rs"]))
    .add_tool(WebFetch::default().max_uses(5).citations(true));

let filtered = Prompt::default()
    // Drop the raw results the code already consumed from the response.
    .add_tool(WebSearch::latest().response_inclusion(ResponseInclusion::Excluded))
    // The newest version without filtering: Haiku 4.5, or zero data retention.
    .add_tool(WebFetch::latest().allowed_callers([AllowedCaller::direct()]));
```

## The MCP connector

The API calls the tools of a remote MCP server (it is
not an MCP client: local servers don't work). It takes a server, one toolset
for it, and one `Beta::McpClient*` flag on the client:

```no_run
use misanthropic::{Beta, Client, Prompt, tool::{McpServer, McpToolset}};

# async fn f(client: Client, token: String) -> Result<(), Box<dyn std::error::Error>> {
let client = client.beta(Beta::McpClient20261121);
let prompt = Prompt::user("Is there a page on turn order?")
    .add_mcp_server(
        McpServer::new("wiki", "https://mcp.example.com/mcp")
            .authorization_token(token),
    )
    // or `.deny([…])`; with neither, every tool is enabled
    .add_tool(McpToolset::new("wiki").allow(["search", "read_page"]));
let response = client.message(&prompt).await?;
# Ok(())
# }
```

`Block::McpToolUse` and its `Block::McpToolResult` come in the same turn, like
a server tool's; `tool_uses()` leaves them out, and a paused turn is resumed
the same way. A `Block::McpToolListing` can come first, so don't assume the
first block is text, and send it back with the turn. The client puts the token
into the request, but a `Prompt` you save doesn't have it: set it again on one
you load, or sending it is an `Error::McpTokenLeftOut`. To have a token
serialized all the same, make it with `key::Token::new(token).serialized()`.
Errors and the log leave the token out, also where a proxy quotes the request. One
shorter than 8 characters is found only by its name in JSON.

## Code execution

The model gets a
sandboxed container with two sub-tools, whose outcomes come back as
`BashCodeExecutionToolResult` and `TextEditorCodeExecutionToolResult` blocks
(a *failed* bash command is still a `Result` with a non-zero `return_code`; the
`Error` variants are for the sub-tool itself failing):

```no_run
use misanthropic::{Prompt, prompt::message::{
    Block, BashCodeExecutionResultContent as Bash,
    TextEditorCodeExecutionResultContent as Edit, Role,
}, tool::ServerMethodDef};

# fn f(response: misanthropic::response::Message) -> Result<(), Box<dyn std::error::Error>> {
let _prompt = Prompt::default()
    .add_message((Role::User, "Sum 1..5 in a file with bash."))?
    .add_tool(ServerMethodDef::code_execution());

// Read the result blocks the container produced (in a response).
for block in response.inner.content.iter() {
    match block {
        Block::BashCodeExecutionToolResult { content, .. } => match content {
            Bash::Result { stdout, return_code, .. } => {
                println!("exit {return_code}: {stdout}");
            }
            Bash::Error { error_code, .. } => eprintln!("bash: {error_code}"),
            _ => {} // #[non_exhaustive]: new result shapes may appear
        },
        Block::TextEditorCodeExecutionToolResult { content, .. } => match content {
            Edit::Create { is_file_update, .. } => println!("created (update={is_file_update})"),
            Edit::View { content, .. } => println!("viewed: {content}"),
            Edit::StrReplace { lines, .. } => println!("edited: {} diff lines", lines.iter().flatten().count()),
            Edit::Error { error_code, .. } => eprintln!("editor: {error_code}"),
            _ => {}
        },
        _ => {}
    }
}
# Ok(())
# }
```

The container's code can call your own tools: mark one with
`MethodBuilder::programmatic`, run its calls as usual, and send the results to
the same container (`examples/programmatic_tool_calling.rs`).

## Tool search

For a large tool set, defer the schemas and let the model find what it needs:
`prompt.add_tool(ServerMethodDef::tool_search_regex())` and
`Prompt::defer_tools`, or `#[method(defer_loading)]` for one method. The tools
it finds are yours, and their calls ordinary ones (`examples/tool_search.rs`).

## The advisor

A second, more capable model that yours can consult
mid-turn. It needs `Beta::AdvisorTool`, and a model at least as capable as the
prompt's. The advice is billed at the advisor's rates, and only counted in
`usage.iterations`:

```no_run
use misanthropic::{Beta, Client, Id, Prompt, prompt::message::Block, tool::Advisor};

# async fn f(client: Client) -> Result<(), Box<dyn std::error::Error>> {
let client = client.beta(Beta::AdvisorTool);
let prompt = Prompt::user("Design a rate limiter.")
    .model(Id::Haiku45)
    .add_tool(Advisor::new(Id::Opus48).max_uses(2).max_tokens(2048));

let response = client.message(&prompt).await?;
for block in response.inner.content.iter() {
    if let Block::AdvisorToolResult { content, .. } = block {
        // `None` for an error, and for advice only the model can read (most
        // advisors newer than Opus 4.8). Send the block back either way.
        println!("advice: {:?}", content.text());
    }
}
# Ok(())
# }
```
