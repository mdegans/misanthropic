# Computer use and browser use — client toolsets

Two **client-executed** toolsets. One definition offers the model a whole set
of tools (17 for a screen, mouse and keyboard; 27 for a browser, plus 4
optional), and *you* run every call: the crate has the definitions and the
typed commands, not a driver for a desktop or a browser.

- `ComputerToolset` (feature `computer`): `tool::computer`.
- `BrowserToolset` (feature `browser`): `tool::browser`. Prefer it when the
  task stays inside web pages.

No beta flag, but they need Claude Opus 4.8 or a Claude 5 model. Older models
have no browser use, and take `tool::Computer` for a screen (`Computer::new(1024, 768)`, `computer_20251124`,
with `Beta::ComputerUse20251124`; for Haiku 4.5
`.version(ComputerVersion::V20250124)` with `Beta::ComputerUse20250124`), whose
calls read as the same `Command`s.

```rust
use misanthropic::{Id, Prompt, tool::{BrowserToolset, ComputerToolset}};

let prompt = Prompt::default()
    .model(Id::Opus48)
    // Members are named by strings; the API refuses one it doesn't know.
    .add_tool(ComputerToolset::latest().disable(["zoom"]))
    .add_tool(BrowserToolset::latest().enable(["read_console"]).cache());
```

A call is a `tool_use` whose `name` is the member (`left_click`) and whose
`toolset_name` is `"computer"` or `"browser"`. **Dispatch on the pair**: the two
share names, and a custom tool may take one. `Command::try_from(&call)` checks
it for you.

Four rules the API or the model hold you to:

1. **Answer with `call.result(…)`**, which echoes the `toolset_name`. A result
   without it is a 400. (`ToolBox` adds it if a tool forgets.)
2. **Run a turn's calls in order, stop at the first failure**, and answer each
   later one with `call.not_executed()`. The `Chat` driver does this.
3. **Answer every call**, an unknown or withheld one with an error result. An
   error result is text only.
4. **Resize screenshots yourself** to the model's image limits; coordinates come
   back in the pixels of what you sent.

A backend is an ordinary `Tool` (add the `async-trait` crate to implement one):

```no_run
use misanthropic::{
    prompt::message::{Image, MediaType},
    tool::{MethodDef, Result, Tool, ComputerToolset, Use},
    tool::computer::{Command, Known},
};

/// Drops into a `ToolBox`, which routes every member's call here.
struct Desktop { /* your screen, mouse and keyboard */ }

#[async_trait::async_trait]
impl Tool for Desktop {
    fn name(&self) -> &str { "desktop" }

    fn definitions(&self) -> Vec<MethodDef> {
        vec![ComputerToolset::latest().into()]
    }

    async fn call(&mut self, call: Use) -> Result {
        let command = match Command::try_from(&call) {
            Ok(Command::Known(command)) => command,
            // A newer member, or input that doesn't fit.
            Ok(Command::Other { action, .. }) => {
                return call.result(format!("Error: can't do {action}.")).error();
            }
            Err(e) => return call.result(e.to_string()).error(),
        };
        match command {
            Known::Screenshot => {
                let png: Vec<u8> = todo!("capture, and scale to the limits");
                call.result(Image::from_compressed(MediaType::Png, png))
            }
            Known::LeftClick(click) => {
                let _at: Option<[u32; 2]> = click.coordinate; // None: the cursor
                call.result("OK")
            }
            // ...
            _ => call.result("Error: not implemented.").error(),
        }
    }
}
```

## The browser's tabs

`new_tab`, `list_tabs`, `switch_tab` and `close_tab` are answered with a
`BrowserState` and nothing else; beside text it is optional, for when a tab, its
title or its url changed. It lists *every* open tab, with exactly one active:

```rust
use misanthropic::{
    prompt::message::{Block, BrowserChange, BrowserState, BrowserTab},
    tool::Use,
};

# fn answer(call: &Use) -> misanthropic::tool::Result {
let state = BrowserState::default()
    .tab(BrowserTab::new("tab-1", "Docs", "https://example.com/docs"))
    .tab(BrowserTab::new("tab-2", "", "about:blank").active())
    .change(BrowserChange::tab_opened("tab-2")); // required for `new_tab`

match call.name.as_ref() {
    "new_tab" => call.result(state),
    _ => call.result([Block::text("Clicked."), state.into()]),
}
# }
```

**Screens and pages are untrusted input.** A page can tell the model what to do.
Run in a throwaway container with no credentials, allow-list hosts, refuse any
scheme but `http` and `https` in `navigate` (the API doesn't check), leave
`javascript_exec` and `file_upload` disabled, and have a human confirm what
can't be undone.
