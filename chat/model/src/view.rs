//! What the browser is shown of the conversation.
//!
//! A loaded transcript can hold things the person chatting should not read
//! by accident: an Agora agent's private memory rides in its opening
//! message. So the backend sends only the last `--recap` messages of what
//! was loaded, plus everything said since, and says how much it left out.

use misanthropic::{
    prompt::{message::Content, Message},
    response::TokenCounts,
};
use serde::{Deserialize, Serialize};

/// The conversation as shown.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct View {
    /// Where the conversation came from and how it is set up.
    pub banner: Banner,
    /// How many messages of the conversation come before
    /// [`messages`](Self::messages) and are not shown.
    pub hidden: usize,
    /// When the first shown message is the tail of a longer one (a line
    /// merged onto a hidden user turn), how many of its blocks are not
    /// shown.
    pub hidden_blocks: usize,
    /// The shown messages, oldest first.
    pub messages: Vec<Message>,
    /// The system prompt, only when the backend allows showing it
    /// (`--show-system`). `None` otherwise, whether or not there is one.
    pub system: Option<Content>,
    /// What the display starts with and may offer.
    pub display: Display,
    /// The last turn's token counts.
    pub last: Option<TokenCounts>,
    /// Token counts summed over the session.
    pub total: TokenCounts,
}

/// The facts of the conversation, shown above it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Banner {
    /// The loaded file's name, or `None` for a fresh chat.
    pub source: Option<String>,
    /// The model requests go to.
    pub model: String,
    /// Messages in the whole conversation.
    pub messages: usize,
    /// Tool definitions in the prompt.
    pub tools: usize,
    /// Names of the server tools among them (web_search, web_fetch, …).
    pub server_tools: Vec<String>,
    /// The effective tool choice, in words.
    pub tool_choice: String,
    /// Whether the tool choice lets server tools run. Those calls leave the
    /// machine (from Anthropic's side); nothing else does but the request.
    pub server_tools_run: bool,
    /// The generation budget per request.
    pub max_tokens: u32,
    /// Where the transcript is saved after every exchange (`--dump`).
    pub dump: Option<String>,
    /// Where requests go, when not to Anthropic (`--base-url`).
    pub endpoint: Option<String>,
    /// What was done to the loaded prompt, and anything else to know.
    pub notes: Vec<String>,
}

/// Display settings the backend was started with.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
pub struct Display {
    /// The system prompt may be shown (`--show-system`); the toggle is
    /// offered only then.
    pub system_allowed: bool,
    /// Thinking is sent to the page (`--show-thinking`), shown at first,
    /// with a toggle to hide it. Without it, none is sent.
    pub thinking: bool,
    /// Tool calls and results are sent to the page (`--print-tool-calls`),
    /// shown at first, with a toggle to hide them. Without it, none are
    /// sent.
    pub tool_calls: bool,
}
