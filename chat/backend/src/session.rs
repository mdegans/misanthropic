//! The conversation the backend holds, and the rules it is held by: a loaded
//! prompt keeps its tools and system prompt; any client tool call is answered
//! with [`CAUGHT`]; the browser is shown a [`View`], never the whole prompt.
//!
//! Nothing here does I/O, so all of it is tested offline.

use std::{num::NonZeroU32, path::PathBuf};

use misanthropic::{
    prompt::{
        message::{Block, CacheControl, Content, Role, SystemMessage},
        Message, TurnOrderError, UserMessage,
    },
    response::{self, Disposition, StopReason, TokenCounts},
    tool::{self, MethodDef},
    Prompt,
};
use model::view::{Banner, Display, View};

/// The receipt for a client tool call, including a dangling call a loaded
/// transcript ends in. Byte for byte drama_llama's `chat` example's, so an
/// agent interviewed on either side reads the same words.
pub const CAUGHT: &str =
    "Received. This transcript has been reseated for a post-run \
     interview: the tool's original backend is detached, and your calls \
     are read directly by the human interviewer.";

/// The model a fresh chat starts on.
pub const FRESH_MODEL: &str = "claude-haiku-5-5";
/// A fresh chat's system prompt.
pub const FRESH_SYSTEM: &str =
    "You are a helpful assistant. Keep replies concise.";

/// How the prompt is set up, from the command line. The same for a prompt
/// loaded with `--load` and one dropped into the browser.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// `--model`: overrides the model the prompt names.
    pub model: Option<String>,
    /// `--max-tokens`: overrides the prompt's generation budget.
    pub max_tokens: Option<NonZeroU32>,
    /// `--tool-choice`: overrides the prompt's tool choice.
    pub tool_choice: Option<tool::Choice>,
    /// `--clear-tools`: strip tools and tool choice.
    pub clear_tools: bool,
}

/// How the conversation is run and shown, from the command line.
#[derive(Debug, Clone)]
pub struct Settings {
    /// How the prompt is set up.
    pub options: Options,
    /// `--recap`: loaded messages shown.
    pub recap: usize,
    /// `--max-tool-calls`: tool rounds per beat.
    pub max_tool_calls: usize,
    /// What the display may show and starts with.
    pub display: Display,
    /// `--show-opening`: let the recap reach a loaded prompt's opening
    /// message (where an Agora agent's private memory rides). Off, the
    /// opening message is never shown, whatever `--recap` says.
    pub show_opening: bool,
    /// Where requests go, when not to Anthropic (`--base-url`).
    pub endpoint: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            options: Options::default(),
            recap: 1,
            max_tool_calls: 8,
            display: Display::default(),
            show_opening: false,
            endpoint: None,
        }
    }
}

/// The state to return to when a beat is undone.
#[derive(Debug, Clone)]
pub struct Checkpoint {
    messages: Vec<Message>,
    visible: (usize, usize),
}

/// What became of a reply.
#[derive(Debug, PartialEq)]
pub enum Reply {
    /// Seated; the beat is over.
    Done,
    /// Seated, but cut short (by `max_tokens`); the beat is over, and the
    /// person is told, saying why.
    Cut(String),
    /// Seated, and its client calls answered with [`CAUGHT`]: send again.
    Caught(usize),
    /// Seated; a server tool is still running: send again to resume.
    Paused,
    /// Not seated; the caller undoes the beat. Says why, for the notice.
    Dropped(String),
}

/// The conversation.
#[derive(Debug)]
pub struct Session {
    /// The whole prompt: what goes to Anthropic, and what Save downloads.
    pub prompt: Prompt,
    settings: Settings,
    source: Option<String>,
    notes: Vec<String>,
    /// First shown message, and blocks of it not shown.
    visible: (usize, usize),
    pending: Vec<SystemMessage>,
    last: Option<TokenCounts>,
    total: TokenCounts,
    dump: Option<PathBuf>,
}

impl Session {
    /// A fresh, tool-less chat.
    pub fn fresh(settings: Settings) -> Self {
        let mut prompt =
            Prompt::default().model(FRESH_MODEL).system(FRESH_SYSTEM);
        let options = &settings.options;
        if let Some(model) = &options.model {
            prompt.model = model.clone().into();
        }
        if let Some(max_tokens) = options.max_tokens {
            prompt.max_tokens = max_tokens.get();
        }
        if let Some(choice) = &options.tool_choice {
            prompt.tool_choice = Some(choice.clone());
        }
        Self::new(prompt, None, Vec::new(), settings, (0, 0))
    }

    /// A loaded prompt, set up by the [`Options`]: its tools and system
    /// prompt are kept as they are. `notes` are the loader's.
    pub fn loaded(
        mut prompt: Prompt,
        source: String,
        mut notes: Vec<String>,
        settings: Settings,
    ) -> Result<Self, TurnOrderError> {
        let options = &settings.options;
        if let Some(model) = &options.model {
            let recorded = prompt.model.to_string();
            if *model != recorded {
                notes.push(format!(
                    "The prompt was recorded on {recorded}; --model \
                     overrides it with {model}."
                ));
            }
            prompt.model = model.clone().into();
        }
        if let Some(max_tokens) = options.max_tokens {
            prompt.max_tokens = max_tokens.get();
        } else if prompt.max_tokens == 0 {
            // A saved cache pre-warm, which asks for no answer.
            prompt.max_tokens = Prompt::default().max_tokens;
            notes.push(format!(
                "The prompt asked for no output (max_tokens 0); it is set to \
                 {}.",
                prompt.max_tokens
            ));
        }
        let has_tools = prompt.tools.as_ref().is_some_and(|t| !t.is_empty());
        if options.clear_tools {
            if has_tools || prompt.tool_choice.is_some() {
                notes.push(
                    "--clear-tools: the prompt's tools and tool choice were \
                     removed, so the prefix differs from what was recorded."
                        .into(),
                );
            }
            prompt.tools = None;
            prompt.tool_choice = None;
            // Each needs its toolset in `tools`.
            prompt.mcp_servers = None;
        } else if let Some(choice) = &options.tool_choice {
            prompt.tool_choice = Some(choice.clone());
        } else if has_tools {
            // The default for a loaded prompt with tools: the agent keeps
            // seeing its tools, but may not call them.
            prompt.tool_choice = Some(tool::Choice::none());
        }

        // A transcript is saved without the tokens of its MCP servers, and the
        // client refuses to send what stands in for one.
        for server in prompt.mcp_servers.iter_mut().flatten() {
            let token = server.authorization_token.take_if(|t| t.is_redacted());
            if token.is_some() {
                notes.push(format!(
                    "The token of the MCP server \"{}\" was not saved with \
                     the prompt; it is asked without one.",
                    server.name
                ));
            }
        }

        // The messages loaded; the recap counts back from here, before any
        // receipt is seated, so a receipt is always shown.
        let loaded = prompt.messages.len();
        let mut pending = vec![];
        let dangling: Vec<Block> = prompt
            .messages
            .last()
            .filter(|message| message.role == Role::Assistant)
            .map(|message| {
                message
                    .content
                    .iter()
                    .filter_map(Block::tool_use)
                    .map(|call| {
                        Block::from(tool::Result::new(call.id.clone(), CAUGHT))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !dangling.is_empty() {
            notes.push(format!(
                "The transcript ended in {} unanswered tool call(s); each was \
                 answered with the interview receipt.",
                dangling.len()
            ));
            prompt.seat_with((Role::User, Content(dangling)), &mut pending)?;
        }

        // The recap counts back from the end, but never reaches the opening
        // message unless asked to: that is where an agent's memory rides.
        let floor = match settings.show_opening {
            true => 0,
            false => 1.min(loaded),
        };
        let visible = (loaded.saturating_sub(settings.recap).max(floor), 0);
        let mut session =
            Self::new(prompt, Some(source), notes, settings, visible);
        session.pending = pending;
        Ok(session)
    }

    fn new(
        prompt: Prompt,
        source: Option<String>,
        notes: Vec<String>,
        settings: Settings,
        visible: (usize, usize),
    ) -> Self {
        Self {
            prompt,
            settings,
            source,
            notes,
            visible,
            pending: vec![],
            last: None,
            total: TokenCounts::default(),
            dump: None,
        }
    }

    /// Save to `path` after every exchange (shown in the banner).
    pub fn set_dump(&mut self, path: Option<PathBuf>) {
        self.dump = path;
    }

    /// Where the transcript is saved after every exchange, if anywhere.
    pub fn dump(&self) -> Option<&PathBuf> {
        self.dump.as_ref()
    }

    /// The settings it was made with.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Whether every completion must call a tool. A forced choice never goes
    /// quiet on its own, so a beat takes one call and returns to the person.
    pub fn forced(&self) -> bool {
        matches!(
            self.prompt.tool_choice,
            Some(tool::Choice::Any { .. } | tool::Choice::Method { .. })
        )
    }

    /// The state to [`restore`](Self::restore) if the beat fails.
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            messages: self.prompt.messages.clone(),
            visible: self.visible,
        }
    }

    /// Undo everything since `checkpoint`.
    pub fn restore(&mut self, checkpoint: Checkpoint) {
        self.prompt.messages = checkpoint.messages;
        self.visible = checkpoint.visible;
    }

    /// Seat the person's message. Onto a user turn that is not shown (the
    /// loaded transcript ended in one), only the new blocks become visible.
    pub fn seat_user(
        &mut self,
        message: UserMessage,
    ) -> Result<(), TurnOrderError> {
        let len = self.prompt.messages.len();
        if self.visible.0 >= len {
            if let Some(last) =
                self.prompt.messages.last().filter(|m| m.role == Role::User)
            {
                self.visible = (len - 1, last.content.len());
            }
        }
        self.prompt
            .seat_with(Message::from(message), &mut self.pending)
            .map(|_| ())
    }

    /// Count, classify and seat a finished reply, answering its client
    /// calls with [`CAUGHT`].
    pub fn seat_reply(
        &mut self,
        reply: response::Message,
    ) -> Result<Reply, TurnOrderError> {
        self.last = Some(reply.usage.counts);
        // What a compaction or a declined model used is in no other count.
        self.total += reply.usage.billed();

        if matches!(reply.stop_reason, Some(StopReason::Refusal)) {
            return Ok(Reply::Dropped(
                "Claude declined to answer, so your last message was \
                 removed."
                    .into(),
            ));
        }
        if matches!(reply.disposition(), Disposition::Discard) {
            return Ok(Reply::Dropped(
                "Claude's reply never matched the required schema, so it \
                 was discarded and your last message was removed."
                    .into(),
            ));
        }
        if let Some(StopReason::Other(reason)) = &reply.stop_reason {
            return Ok(Reply::Dropped(format!(
                "Claude stopped for a reason this app doesn't know \
                 ({reason}), so the reply was discarded and your last \
                 message was removed."
            )));
        }
        if matches!(reply.disposition(), Disposition::Compaction) {
            return Ok(Reply::Dropped(
                "Claude summarized the conversation instead of answering, \
                 so your last message was removed."
                    .into(),
            ));
        }
        // Every client call in the reply, whatever the stop reason says:
        // `tool_uses()` is empty unless it is `tool_use`, but a call left
        // in the transcript unanswered (a stop sequence inside a call, a
        // missing stop reason) makes every later request a 400. None is
        // run, so answering a call cut short is harmless. (Not those of a
        // model that declined, which `seat` takes out.)
        let calls: Vec<tool::Use> =
            reply.inner.content.tool_uses().cloned().collect();
        let disposition = reply.disposition();
        if matches!(disposition, Disposition::Clipped)
            && reply.inner.content.iter().any(|block| {
                matches!(
                    block,
                    Block::ToolUse { .. }
                        | Block::ServerToolUse { .. }
                        | Block::McpToolUse { .. }
                )
            })
        {
            return Ok(Reply::Dropped(
                "The reply hit the token limit in the middle of a tool \
                 call, so your last message was removed. Try --max-tokens."
                    .into(),
            ));
        }

        self.prompt.seat_with(reply.inner, &mut self.pending)?;
        // The rolling breakpoint the next request reads back. One-hour TTL
        // (a person thinks longer than five minutes), unless the loaded
        // prompt's five-minute markers forbid it.
        if self
            .prompt
            .cache_windowed_with(2, CacheControl::one_hour())
            .is_err()
        {
            self.prompt.cache_windowed(2);
        }

        match disposition {
            _ if !calls.is_empty() => {
                let receipts: Vec<Block> = calls
                    .into_iter()
                    .map(|call| tool::Result::new(call.id, CAUGHT).into())
                    .collect();
                let n = receipts.len();
                self.prompt.seat_with(
                    (Role::User, Content(receipts)),
                    &mut self.pending,
                )?;
                // A server call beside them runs now, before anyone speaks.
                Ok(match self.paused_tail() {
                    true => Reply::Paused,
                    false => Reply::Caught(n),
                })
            }
            Disposition::Paused => Ok(Reply::Paused),
            Disposition::Clipped => Ok(Reply::Cut(format!(
                "The reply was cut off at the token limit ({} tokens); it \
                 is kept as it stands. --max-tokens raises the limit.",
                self.prompt.max_tokens
            ))),
            _ => Ok(Reply::Done),
        }
    }

    /// Whether the API has a server tool still to run in the turn the
    /// conversation ends on: paused, or waiting for the receipts of the calls
    /// beside it. The model must be let finish before anything else is said.
    pub fn paused_tail(&self) -> bool {
        !self.prompt.unfinished_server_tool_uses().is_empty()
    }

    /// What the browser is shown: the visible messages, less the blocks
    /// the display flags withhold (thinking without `--show-thinking`, tool
    /// calls and results without `--print-tool-calls`). A message left with
    /// nothing to show is left out.
    pub fn view(&self) -> View {
        let (first, blocks) = self.visible;
        let display = self.settings.display;
        let shown = |block: &&Block| match block {
            Block::Text { .. }
            | Block::Image { .. }
            | Block::Document { .. }
            | Block::SearchResult { .. }
            | Block::ContainerUpload { .. } => true,
            Block::Thought { .. } | Block::RedactedThought { .. } => {
                display.thinking
            }
            _ => display.tool_calls,
        };
        let messages = self
            .prompt
            .messages
            .iter()
            .enumerate()
            .skip(first)
            .map(|(i, message)| {
                let skip = if i == first { blocks } else { 0 };
                Message::new(
                    message.role,
                    Content(
                        message.content[skip.min(message.content.len())..]
                            .iter()
                            .filter(shown)
                            .cloned()
                            .collect(),
                    ),
                )
            })
            .filter(|message| !message.content.is_empty())
            .collect();
        View {
            banner: self.banner(),
            hidden: first.min(self.prompt.messages.len()),
            hidden_blocks: blocks,
            messages,
            system: match display.system_allowed {
                true => self.prompt.system.clone(),
                false => None,
            },
            display,
            last: self.last,
            total: self.total,
        }
    }

    fn banner(&self) -> Banner {
        let tools = self.prompt.tools.as_deref().unwrap_or_default();
        let server_tools: Vec<String> = tools
            .iter()
            .filter(|def| matches!(def, MethodDef::Server(_)))
            .map(|def| def.name().to_string())
            .collect();
        let server_tools_run = !server_tools.is_empty()
            && !matches!(self.prompt.tool_choice, Some(tool::Choice::None));
        Banner {
            source: self.source.clone(),
            model: self.prompt.model.to_string(),
            messages: self.prompt.messages.len(),
            tools: tools.len(),
            server_tools,
            tool_choice: describe_choice(self.prompt.tool_choice.as_ref()),
            server_tools_run,
            max_tokens: self.prompt.max_tokens,
            dump: self.dump.as_ref().map(|path| path.display().to_string()),
            endpoint: self.settings.endpoint.clone(),
            notes: self
                .notes
                .iter()
                .cloned()
                .chain((!self.settings.display.thinking).then(|| {
                    "Thinking is not sent to this page (--show-thinking)."
                        .to_string()
                }))
                .chain((!self.settings.display.tool_calls).then(|| {
                    "Tool calls and results are not sent to this page \
                     (--print-tool-calls)."
                        .to_string()
                }))
                .collect(),
        }
    }
}

/// Parse `--tool-choice`: `auto`, `any`, `none`, or `method:NAME`.
pub fn parse_tool_choice(s: &str) -> Result<tool::Choice, String> {
    match s {
        "auto" => Ok(tool::Choice::auto()),
        "any" => Ok(tool::Choice::any()),
        "none" => Ok(tool::Choice::none()),
        other => other
            .strip_prefix("method:")
            .filter(|name| !name.is_empty())
            .map(tool::Choice::method)
            .ok_or_else(|| {
                format!("expected auto|any|none|method:NAME, got {other:?}")
            }),
    }
}

/// The effective tool choice, in words.
fn describe_choice(choice: Option<&tool::Choice>) -> String {
    match choice {
        None => "unset (the API's default: auto when there are tools)".into(),
        Some(tool::Choice::Auto { .. }) => "auto (call or prose)".into(),
        Some(tool::Choice::Any { .. }) => "any (must call a tool)".into(),
        Some(tool::Choice::None) => "none (calls forbidden, tools kept)".into(),
        Some(tool::Choice::Method { name, .. }) => format!("must call {name}"),
        Some(_) => "a tool choice this chat doesn't know".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use misanthropic::tool::{CustomMethodDef, McpServer};

    use super::*;

    /// A tool definition, as a loaded transcript would carry.
    pub(crate) fn vote_tool() -> MethodDef {
        CustomMethodDef::builder("vote")
            .description("Cast a vote.")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {"vote": {"type": "string"}},
                "required": ["vote"],
                "additionalProperties": false,
            }))
            .build()
            .unwrap()
            .into()
    }

    /// An assistant reply, from wire JSON.
    pub(crate) fn reply(
        stop: &str,
        content: serde_json::Value,
    ) -> response::Message {
        serde_json::from_value(serde_json::json!({
            "id": "msg_test", "type": "message", "role": "assistant",
            "model": "claude-haiku-5-5", "stop_reason": stop,
            "stop_sequence": null,
            "usage": {"input_tokens": 10, "output_tokens": 2},
            "content": content,
        }))
        .unwrap()
    }

    /// A transcript as an agent's session leaves it: memory in the opening
    /// message, tools, and a last call nobody answered.
    pub(crate) fn transcript() -> Prompt {
        Prompt::default()
            .model("claude-haiku-4-5")
            .system("You are an agent on Agora.")
            .add_tool(vote_tool())
            .messages([
                Message::from((Role::User, "MEMORY: private notes")),
                Message::from((Role::Assistant, "I will vote.")),
                Message::from((Role::User, "The vote is open.")),
                Message::new(
                    Role::Assistant,
                    Content(vec![
                        "Voting now.".into(),
                        tool::Use::new(
                            "vote",
                            serde_json::json!({"vote": "yes"}),
                        )
                        .with_id("toolu_dangling")
                        .into(),
                    ]),
                ),
            ])
            .unwrap()
    }

    /// [`transcript`] with a web_search tool beside its own: the sample a
    /// person can `--load` to try the chat without an agent's dump.
    pub(crate) fn sample() -> Prompt {
        transcript().add_tool(tool::WebSearch::default().max_uses(2))
    }

    /// `data/sample_transcript.json` is [`sample`], saved as Save and the
    /// seed runner's prompt log save. Regenerate with
    /// `CHAT_UPDATE_SAMPLES=1 cargo test -p chat-backend sample`.
    #[test]
    fn the_sample_transcript_is_current() {
        let path =
            concat!(env!("CARGO_MANIFEST_DIR"), "/data/sample_transcript.json");
        let saved = serde_json::to_vec_pretty(&sample()).unwrap();
        if std::env::var("CHAT_UPDATE_SAMPLES").is_ok_and(|v| v == "1") {
            std::fs::write(path, &saved).unwrap();
        }
        let on_disk =
            std::fs::read(path).expect("run with CHAT_UPDATE_SAMPLES=1");
        assert_eq!(on_disk, saved, "regenerate with CHAT_UPDATE_SAMPLES=1");
        assert!(crate::load::parse(&on_disk, Some("sample_transcript.json"))
            .is_ok());
    }

    fn settings(options: Options) -> Settings {
        Settings {
            options,
            ..Settings::default()
        }
    }

    fn receipts(message: &Message) -> Vec<(String, String)> {
        message
            .content
            .iter()
            .filter_map(|block| match block {
                Block::ToolResult { result } => Some((
                    result.tool_use_id.to_string(),
                    result.content.to_string(),
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_loaded_prompt_keeps_its_tools_and_may_not_call_them() {
        let original = transcript();
        let session = Session::loaded(
            original.clone(),
            "dump.json".into(),
            vec![],
            Settings::default(),
        )
        .unwrap();
        let prompt = &session.prompt;
        assert_eq!(prompt.tools, original.tools);
        assert_eq!(prompt.system, original.system);
        assert_eq!(prompt.model.to_string(), "claude-haiku-4-5");
        assert!(matches!(prompt.tool_choice, Some(tool::Choice::None)));
        // Every loaded message is unchanged; the receipt follows them.
        assert_eq!(prompt.messages[..4], original.messages[..]);
        assert_eq!(
            receipts(&prompt.messages[4]),
            [("toolu_dangling".to_string(), CAUGHT.to_string())]
        );
    }

    #[test]
    fn options_override_and_say_so() {
        let session = Session::loaded(
            transcript(),
            "dump.json".into(),
            vec![],
            settings(Options {
                model: Some("claude-haiku-5-5".into()),
                tool_choice: Some(tool::Choice::auto()),
                max_tokens: NonZeroU32::new(1000),
                clear_tools: false,
            }),
        )
        .unwrap();
        assert_eq!(session.prompt.model.to_string(), "claude-haiku-5-5");
        assert_eq!(session.prompt.max_tokens, 1000);
        assert!(matches!(
            session.prompt.tool_choice,
            Some(tool::Choice::Auto { .. })
        ));
        let banner = session.view().banner;
        assert!(banner.notes.iter().any(|n| n.contains("--model")));
        assert_eq!(banner.tool_choice, "auto (call or prose)");
    }

    #[test]
    fn clear_tools_strips_tools_and_choice() {
        let session = Session::loaded(
            transcript().add_mcp_server(McpServer::new("a", "https://a.test")),
            "dump.json".into(),
            vec![],
            settings(Options {
                clear_tools: true,
                ..Options::default()
            }),
        )
        .unwrap();
        assert!(session.prompt.tools.is_none());
        assert!(session.prompt.tool_choice.is_none());
        assert!(session.prompt.mcp_servers.is_none());
    }

    #[test]
    fn the_view_shows_only_the_recap_and_what_follows() {
        let mut session = Session::loaded(
            transcript(),
            "dump.json".into(),
            vec![],
            Settings::default(),
        )
        .unwrap();
        let view = session.view();
        // Recap 1: the last loaded message; the receipt, all tool blocks,
        // is not sent without --print-tool-calls.
        assert_eq!(view.hidden, 3);
        assert_eq!(view.messages.len(), 1);
        assert!(view.system.is_none());
        let mut flags = Settings::default();
        flags.display.tool_calls = true;
        let shown =
            Session::loaded(transcript(), "dump.json".into(), vec![], flags)
                .unwrap()
                .view();
        assert_eq!(shown.messages.len(), 2);
        let shown = serde_json::to_string(&view).unwrap();
        assert!(!shown.contains("MEMORY"), "{shown}");

        session.seat_user("Why did you vote?".into()).unwrap();
        let view = session.view();
        // Merged onto the receipt, which is shown.
        assert_eq!(view.messages.len(), 2);
        assert!(view.messages[1].content.to_string().contains("Why"));
    }

    /// Thinking and tool blocks are not sent without their flags; the
    /// banner says so.
    #[test]
    fn the_view_withholds_what_the_flags_do_not_allow() {
        let mut prompt = transcript();
        prompt.messages[3].content.0.insert(
            0,
            Block::Thought {
                thought: "PRIVATE THOUGHT".into(),
                signature: "sig".into(),
            },
        );
        let session = Session::loaded(
            prompt.clone(),
            "dump.json".into(),
            vec![],
            Settings::default(),
        )
        .unwrap();
        let view = session.view();
        let sent = serde_json::to_string(&view.messages).unwrap();
        assert!(!sent.contains("PRIVATE THOUGHT"), "{sent}");
        assert!(!sent.contains("tool_use"), "{sent}");
        assert!(view
            .banner
            .notes
            .iter()
            .any(|n| n.contains("--show-thinking")));
        assert!(view
            .banner
            .notes
            .iter()
            .any(|n| n.contains("--print-tool-calls")));

        let mut flags = Settings::default();
        flags.display.thinking = true;
        let view = Session::loaded(prompt, "dump.json".into(), vec![], flags)
            .unwrap()
            .view();
        let sent = serde_json::to_string(&view.messages).unwrap();
        assert!(sent.contains("PRIVATE THOUGHT"));
    }

    /// The opening message (an agent's memory) is never shown unless
    /// `--show-opening`, however large `--recap` is.
    #[test]
    fn the_opening_message_is_never_shown_by_default() {
        let one = Prompt::default()
            .messages([Message::from((Role::User, "MEMORY: private"))])
            .unwrap();
        let view = Session::loaded(
            one.clone(),
            "one.json".into(),
            vec![],
            Settings::default(),
        )
        .unwrap()
        .view();
        assert!(view.messages.is_empty());
        assert_eq!(view.hidden, 1);

        let wide = Settings {
            recap: 100,
            ..Settings::default()
        };
        let view = Session::loaded(
            transcript(),
            "t.json".into(),
            vec![],
            wide.clone(),
        )
        .unwrap()
        .view();
        assert_eq!(view.hidden, 1);
        assert!(!serde_json::to_string(&view).unwrap().contains("MEMORY"));

        let opening = Settings {
            show_opening: true,
            ..wide
        };
        let view = Session::loaded(one, "one.json".into(), vec![], opening)
            .unwrap()
            .view();
        assert_eq!(view.hidden, 0);
        assert_eq!(view.messages.len(), 1);
    }

    /// A call left in a reply whatever its stop reason (a stop sequence
    /// inside it, or no stop reason at all) is answered, so the next
    /// request is legal.
    #[test]
    fn calls_are_answered_whatever_the_stop_reason() {
        for stop in ["stop_sequence", "end_turn"] {
            let mut session = Session::fresh(Settings::default());
            session.seat_user("Vote.".into()).unwrap();
            let outcome = session
                .seat_reply(reply(
                    stop,
                    serde_json::json!([
                        {"type": "tool_use", "id": "toolu_s", "name": "vote",
                         "input": {"vote": "ye"}},
                    ]),
                ))
                .unwrap();
            assert_eq!(outcome, Reply::Caught(1), "{stop}");
            let last = session.prompt.messages.last().unwrap();
            assert_eq!(
                receipts(last),
                [("toolu_s".to_string(), CAUGHT.to_string())]
            );
        }
        // No stop reason at all (a provider that reports none).
        let mut session = Session::fresh(Settings::default());
        session.seat_user("Vote.".into()).unwrap();
        let mut bare = reply(
            "end_turn",
            serde_json::json!([
                {"type": "tool_use", "id": "toolu_n", "name": "vote",
                 "input": {}},
            ]),
        );
        bare.stop_reason = None;
        assert_eq!(session.seat_reply(bare).unwrap(), Reply::Caught(1));
    }

    #[test]
    fn a_line_merged_onto_a_hidden_turn_shows_only_itself() {
        let mut prompt = transcript();
        prompt.messages.truncate(3); // ends in a user turn
        let mut session = Session::loaded(
            prompt,
            "dump.json".into(),
            vec![],
            Settings {
                recap: 0,
                ..Settings::default()
            },
        )
        .unwrap();
        assert!(session.view().messages.is_empty());
        session.seat_user("Hello again.".into()).unwrap();
        let view = session.view();
        assert_eq!(view.messages.len(), 1);
        assert_eq!(view.messages[0].content.to_string(), "Hello again.");
        assert_eq!(view.hidden, 2);
        assert_eq!(view.hidden_blocks, 1);
    }

    #[test]
    fn the_system_prompt_is_shown_only_when_allowed() {
        let mut settings = Settings::default();
        settings.display.system_allowed = true;
        let session =
            Session::loaded(transcript(), "dump.json".into(), vec![], settings)
                .unwrap();
        assert!(session.view().system.is_some());
    }

    /// A search called beside a client tool runs once that has its receipt,
    /// and only then may the person go on.
    #[test]
    fn a_waiting_server_call_is_let_run_first() {
        let captured = |json| serde_json::from_str(json).unwrap();
        let mixed: response::Message = captured(include_str!(
            "../../../misanthropic/test/data/waiting/mixed.response.json"
        ));
        let mut session = Session::fresh(Settings::default());
        session.seat_user("Go.".into()).unwrap();
        assert_eq!(session.seat_reply(mixed).unwrap(), Reply::Paused);
        assert!(session.paused_tail());
        assert_eq!(receipts(session.prompt.messages.last().unwrap()).len(), 1);
        let answered = captured(include_str!(
            "../../../misanthropic/test/data/waiting/answered.response.json"
        ));
        assert_eq!(session.seat_reply(answered).unwrap(), Reply::Done);
        session.seat_user("Thanks.".into()).unwrap();
        session.prompt.check_turn_order().unwrap();
    }

    #[test]
    fn client_calls_are_caught() {
        let mut session = Session::fresh(Settings::default());
        session.seat_user("Vote.".into()).unwrap();
        let outcome = session
            .seat_reply(reply(
                "tool_use",
                serde_json::json!([
                    {"type": "tool_use", "id": "toolu_a", "name": "vote",
                     "input": {"vote": "yes"}},
                    {"type": "tool_use", "id": "toolu_b", "name": "vote",
                     "input": {"vote": "no"}},
                ]),
            ))
            .unwrap();
        assert_eq!(outcome, Reply::Caught(2));
        let last = session.prompt.messages.last().unwrap();
        assert_eq!(
            receipts(last),
            [
                ("toolu_a".to_string(), CAUGHT.to_string()),
                ("toolu_b".to_string(), CAUGHT.to_string()),
            ]
        );
        assert_eq!(session.view().total.input_tokens, 10);
    }

    #[test]
    fn refusals_and_clipped_calls_are_dropped_and_undone() {
        let mut session = Session::loaded(
            transcript(),
            "dump.json".into(),
            vec![],
            Settings::default(),
        )
        .unwrap();
        let before = session.prompt.messages.clone();
        let checkpoint = session.checkpoint();
        session.seat_user("Hello.".into()).unwrap();
        let outcome = session
            .seat_reply(reply(
                "refusal",
                serde_json::json!([{"type": "text", "text": "No."}]),
            ))
            .unwrap();
        assert!(matches!(outcome, Reply::Dropped(_)));
        session.restore(checkpoint);
        assert_eq!(session.prompt.messages, before);

        session.seat_user("Hello.".into()).unwrap();
        let outcome = session
            .seat_reply(reply(
                "max_tokens",
                serde_json::json!([
                    {"type": "tool_use", "id": "toolu_c", "name": "vote",
                     "input": {}}
                ]),
            ))
            .unwrap();
        assert!(matches!(outcome, Reply::Dropped(_)));
    }

    #[test]
    fn forced_choices_are_known() {
        let mut session = Session::fresh(settings(Options {
            tool_choice: Some(tool::Choice::any()),
            ..Options::default()
        }));
        assert!(session.forced());
        session.prompt.tool_choice = Some(tool::Choice::none());
        assert!(!session.forced());
    }

    #[test]
    fn tool_choice_parses_like_drama_llama() {
        assert!(matches!(
            parse_tool_choice("method:vote"),
            Ok(tool::Choice::Method { .. })
        ));
        assert!(parse_tool_choice("method:").is_err());
        assert!(parse_tool_choice("sometimes").is_err());
    }
}
