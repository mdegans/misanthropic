//! OpenAI-compatible types and conversion from [misanthropic] primitives.
//!
//! This module provides types matching the [OpenAI Chat Completions API],
//! and conversion impls to translate [`Prompt`], [`Message`], and tool types
//! between the Anthropic and OpenAI formats. This enables using misanthropic
//! as the canonical representation for prompts, then serializing to either
//! the Anthropic Messages API or OpenAI-compatible endpoints (like [Ollama]).
//!
//! # What is left out
//!
//! What the chat completions format has no place for is dropped: thinking,
//! documents, search results, container uploads, server tools and their
//! results, images by file id or in an assistant's turn, and any block this
//! crate doesn't know ([`Block::Other`]). [`Prompt::has_unknown`] says whether
//! there is one. A turn with nothing else, such as one that is only thinking,
//! is left out whole.
//!
//! Of the settings, only the model, `max_tokens`, `temperature`, `top_p`, the
//! stop sequences, `stream`, custom tools and the tool choice are converted. A
//! choice of a tool that is not among those is dropped with it.
//! The [output format](crate::Prompt::output_config) is not, so nothing holds
//! the reply to a schema, and [`reasoning_effort`] is left for you to set.
//!
//! So is anything but text in a tool's result: one that is an image arrives
//! empty. That the call failed ([`is_error`]) has no field of its own there,
//! so the text says it: it begins with `Error:`.
//!
//! # Feature
//!
//! This module is gated behind the `openai` feature:
//!
//! ```toml
//! misanthropic = { version = "1", features = ["openai"] }
//! ```
//!
//! [OpenAI Chat Completions API]: https://platform.openai.com/docs/api-reference/chat
//! [Ollama]: https://ollama.com/blog/openai-compatibility
//! [`Prompt`]: crate::Prompt
//! [`Message`]: crate::prompt::Message
//! [`Block::Other`]: crate::prompt::message::Block::Other
//! [`Prompt::has_unknown`]: crate::Prompt::has_unknown
//! [`is_error`]: crate::tool::Result::is_error()
//! [`reasoning_effort`]: crate::openai::ChatCompletionRequest::reasoning_effort

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Prompt;
use crate::Text;
use crate::prompt::Message;
use crate::prompt::message::{Block, Content, Image, MediaType, Role};
use crate::tool;
use crate::utils::cold_path;

// ---------------------------------------------------------------------------
// Request types
// ---------------------------------------------------------------------------

/// An OpenAI-compatible chat completion request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionRequest {
    /// Model identifier (e.g. `"gpt-4"`, `"cogito:14b"`).
    pub model: String,
    /// The conversation messages.
    pub messages: Vec<ChatMessage>,
    /// Tool definitions available to the model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ChatTool>>,
    /// How the model should choose which tool to call.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<ChatToolChoice>,
    /// Sampling temperature (0.0–2.0).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Maximum tokens to generate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Nucleus sampling parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    /// Stop sequences.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<Vec<String>>,
    /// Whether to stream the response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
    /// Reasoning effort for models that support extended thinking (e.g. Ollama
    /// with cogito). Ollama maps this to its `think` parameter — `None` variant
    /// disables thinking entirely.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
}

/// Reasoning effort level for extended thinking models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ReasoningEffort {
    /// No reasoning/thinking — fastest, lowest quality.
    None,
    /// Minimal reasoning.
    Low,
    /// Moderate reasoning.
    Medium,
    /// Full reasoning — slowest, highest quality.
    High,
}

/// A message in the chat completions format.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<ChatContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ChatToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Role in the OpenAI chat format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ChatRole {
    System,
    User,
    Assistant,
    Tool,
}

/// Content can be a plain string or an array of content parts (for images).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ChatContent {
    /// Plain text content.
    Text(String),
    /// Array of content parts (text + images).
    Parts(Vec<ChatContentPart>),
}

/// A content part in a multi-part message.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ChatContentPart {
    /// Text content part.
    Text { text: String },
    /// Image URL content part (supports `data:` URIs for inline images).
    ImageUrl { image_url: ImageUrl },
}

/// An image URL reference.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageUrl {
    /// URL or `data:image/{format};base64,{data}` for inline images.
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

// ---------------------------------------------------------------------------
// Tool types
// ---------------------------------------------------------------------------

/// An OpenAI-compatible tool definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatTool {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ChatFunction,
}

/// A function definition within a tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatFunction {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// Tool choice constraint.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum ChatToolChoice {
    /// A string like "auto", "none", or "required".
    String(String),
    /// A specific function choice.
    Object {
        #[serde(rename = "type")]
        kind: String,
        function: ChatToolChoiceFunction,
    },
}

/// Specifies a particular function for tool choice.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatToolChoiceFunction {
    pub name: String,
}

/// A tool call from the assistant.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ChatFunctionCall,
}

/// A function call within a tool call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatFunctionCall {
    pub name: String,
    /// JSON-encoded arguments string.
    pub arguments: String,
}

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

/// An OpenAI-compatible chat completion response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionResponse {
    #[serde(default)]
    pub id: String,
    pub choices: Vec<ChatChoice>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub usage: Option<ChatUsage>,
}

/// A choice in the response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatChoice {
    #[serde(default)]
    pub index: u32,
    pub message: ChatMessage,
    #[serde(default)]
    pub finish_reason: Option<String>,
}

/// Token usage statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatUsage {
    #[serde(default)]
    pub prompt_tokens: u32,
    #[serde(default)]
    pub completion_tokens: u32,
    #[serde(default)]
    pub total_tokens: u32,
}

// ---------------------------------------------------------------------------
// Streaming types
// ---------------------------------------------------------------------------

/// A streaming chunk from the chat completions API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionChunk {
    #[serde(default)]
    pub id: String,
    pub choices: Vec<ChatChunkChoice>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub usage: Option<ChatUsage>,
}

/// A choice within a streaming chunk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatChunkChoice {
    #[serde(default)]
    pub index: u32,
    pub delta: ChatDelta,
    #[serde(default)]
    pub finish_reason: Option<String>,
}

/// Delta content in a streaming chunk.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatDelta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<ChatRole>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ChatToolCallDelta>>,
}

/// A partial tool call in a streaming delta.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatToolCallDelta {
    pub index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<ChatFunctionCallDelta>,
}

/// Partial function call data in a streaming delta.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatFunctionCallDelta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
}

// ---------------------------------------------------------------------------
// Accumulator for streaming chunks
// ---------------------------------------------------------------------------

/// Accumulates streaming [`ChatCompletionChunk`]s into a complete
/// [`Message`].
///
/// Feed chunks via [`process_chunk`] and call [`into_message`] when the
/// stream is done.
///
/// [`process_chunk`]: ChatStreamAccumulator::process_chunk
/// [`into_message`]: ChatStreamAccumulator::into_message
#[derive(Debug, Default)]
pub struct ChatStreamAccumulator {
    content: String,
    /// By the index the server gives each, which may be any number: a list
    /// long enough to hold it could fill the memory.
    tool_calls: BTreeMap<u32, AccumulatedToolCall>,
    finish_reason: Option<String>,
}

#[derive(Debug, Default)]
struct AccumulatedToolCall {
    id: String,
    name: String,
    arguments: String,
}

impl ChatStreamAccumulator {
    /// Create a new empty accumulator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Process a streaming chunk, accumulating its content. All choices go
    /// into the one message, so don't ask for more than one (`n`).
    pub fn process_chunk(&mut self, chunk: ChatCompletionChunk) {
        for choice in chunk.choices {
            if let Some(reason) = choice.finish_reason {
                self.finish_reason = Some(reason);
            }

            let delta = choice.delta;

            if let Some(text) = delta.content {
                self.content.push_str(&text);
            }

            if let Some(calls) = delta.tool_calls {
                for call_delta in calls {
                    let acc =
                        self.tool_calls.entry(call_delta.index).or_default();

                    if let Some(id) = call_delta.id {
                        acc.id = id;
                    }
                    if let Some(func) = call_delta.function {
                        if let Some(name) = func.name {
                            acc.name = name;
                        }
                        if let Some(args) = func.arguments {
                            acc.arguments.push_str(&args);
                        }
                    }
                }
            }
        }
    }

    /// The finish reason from the final chunk, if received.
    pub fn finish_reason(&self) -> Option<&str> {
        self.finish_reason.as_deref()
    }

    /// Consume the accumulator and produce a misanthropic [`Message`].
    ///
    /// Returns `None` if no content or tool calls were accumulated. A call
    /// whose arguments were cut off keeps them as a string, as in
    /// [`tool::Use`]'s `From<ChatToolCall>`.
    pub fn into_message(self) -> Option<Message> {
        let has_content = !self.content.is_empty();
        let has_tools = !self.tool_calls.is_empty();

        if !has_content && !has_tools {
            return None;
        }

        let mut blocks: Vec<Block> = Vec::new();

        if has_content {
            blocks.push(Block::Text {
                text: Text::from(self.content),
                citations: None,
                cache_control: None,
            });
        }

        for call in self.tool_calls.into_values() {
            blocks.push(Block::ToolUse {
                call: tool::Use::new(call.name, input(call.arguments))
                    .with_id(call.id),
            });
        }

        Some(Message::new(Role::Assistant, Content(blocks)))
    }
}

// ---------------------------------------------------------------------------
// Conversions: misanthropic → OpenAI
// ---------------------------------------------------------------------------

impl From<&Prompt> for ChatCompletionRequest {
    fn from(prompt: &Prompt) -> Self {
        let mut messages = Vec::new();

        // System message
        if let Some(system) = &prompt.system {
            messages.push(ChatMessage {
                role: ChatRole::System,
                content: Some(ChatContent::Text(content_to_text(system))),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            });
        }

        // Conversation messages
        let last_user = prompt.messages.iter().rposition(|m| m.role.is_user());
        for (i, msg) in prompt.messages.iter().enumerate() {
            // OpenAI has no `clear_at`: leave out what Anthropic would no
            // longer show the model.
            if msg.is_turn_scoped() && last_user.is_some_and(|last| i < last) {
                continue;
            }
            messages.extend(message_to_chat_messages(msg));
        }

        // Tools. Server tools have no OpenAI chat-completions equivalent in
        // this shim, so only custom methods are forwarded.
        let tools = prompt.tools.as_ref().map(|methods| {
            methods
                .iter()
                .filter_map(|t| t.as_method())
                .map(ChatTool::from)
                .collect::<Vec<_>>()
        });
        // OpenAI takes no empty list, and no choice among none, or of one that
        // was left out.
        let none_left = tools.as_ref().is_some_and(Vec::is_empty);
        let tools = tools.filter(|_| !none_left);
        let is_left = |choice: &&tool::Choice| match choice {
            tool::Choice::Method { name, .. } => tools
                .iter()
                .flatten()
                .any(|tool| tool.function.name == *name),
            _ => !none_left,
        };

        // Tool choice
        let tool_choice =
            prompt.tool_choice.as_ref().filter(is_left).map(|choice| {
                match choice {
                    tool::Choice::Auto { .. } => {
                        ChatToolChoice::String("auto".to_string())
                    }
                    tool::Choice::Any { .. } => {
                        ChatToolChoice::String("required".to_string())
                    }
                    tool::Choice::Method { name, .. } => {
                        ChatToolChoice::Object {
                            kind: "function".to_string(),
                            function: ChatToolChoiceFunction {
                                name: name.clone(),
                            },
                        }
                    }
                    tool::Choice::None => {
                        ChatToolChoice::String("none".to_string())
                    }
                }
            });

        ChatCompletionRequest {
            model: prompt.model.to_string(),
            messages,
            tools,
            tool_choice,
            temperature: prompt.temperature,
            max_tokens: Some(prompt.max_tokens),
            top_p: prompt.top_p,
            stop: prompt
                .stop_sequences
                .as_ref()
                .map(|seqs| seqs.iter().map(|s| s.to_string()).collect()),
            stream: prompt.stream,
            reasoning_effort: None,
        }
    }
}

impl From<&tool::CustomMethodDef> for ChatTool {
    fn from(method: &tool::CustomMethodDef) -> Self {
        ChatTool {
            kind: "function".to_string(),
            function: ChatFunction {
                name: method.name.to_string(),
                description: method.description.to_string(),
                parameters: method.schema.clone(),
            },
        }
    }
}

/// No arguments are an empty [`input`]. Arguments that are not a JSON object,
/// as when `max_tokens` cuts them off, are kept as they came, in a
/// [`String`](serde_json::Value::String): a tool that takes an object refuses
/// it, and it goes back to an OpenAI-compatible server unchanged. Anthropic
/// refuses it, so replace it before sending the conversation there.
///
/// [`input`]: tool::Use::input
impl From<ChatToolCall> for tool::Use {
    fn from(call: ChatToolCall) -> Self {
        Self::new(call.function.name, input(call.function.arguments))
            .with_id(call.id)
    }
}

/// If the call [failed](tool::Result::is_error), the text begins with
/// `Error:`. Anything but text is left out.
impl From<&tool::Result> for ChatMessage {
    fn from(result: &tool::Result) -> Self {
        ChatMessage {
            role: ChatRole::Tool,
            content: Some(ChatContent::Text(result_to_text(result))),
            tool_calls: None,
            tool_call_id: Some(result.tool_use_id.to_string()),
            name: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Conversions: OpenAI → misanthropic
// ---------------------------------------------------------------------------

impl ChatCompletionResponse {
    /// Extract the first choice's message as a misanthropic [`Message`].
    ///
    /// Returns `None` if no choices are present. A choice with neither text nor
    /// tool calls is a [`Message`] without content. Images are left out.
    pub fn into_message(self) -> Option<Message> {
        let choice = self.choices.into_iter().next()?;
        Some(chat_message_to_message(choice.message))
    }

    /// The finish reason from the first choice.
    pub fn finish_reason(&self) -> Option<&str> {
        self.choices
            .first()
            .and_then(|c| c.finish_reason.as_deref())
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// A call's [`input`](tool::Use::input) from its `arguments`. See
/// [`tool::Use`]'s `From<ChatToolCall>`.
fn input(arguments: String) -> serde_json::Value {
    if arguments.trim().is_empty() {
        return serde_json::Map::new().into();
    }
    match serde_json::from_str::<serde_json::Map<_, _>>(&arguments) {
        Ok(object) => object.into(),
        Err(_) => {
            cold_path();
            arguments.into()
        }
    }
}

/// A call's `arguments` from its [`input`](tool::Use::input): the inverse of
/// [`input`].
fn arguments(input: &serde_json::Value) -> String {
    match input {
        // Not a JSON object when it came: see `input`.
        serde_json::Value::String(raw) => raw.clone(),
        input => input.to_string(),
    }
}

/// The text of a tool's result, which says so if the call failed: the format
/// has no field for it.
fn result_to_text(result: &tool::Result) -> String {
    let text = content_to_text(&result.content);
    if !result.is_error() || text.starts_with("Error:") {
        text
    } else {
        format!("Error: {text}").trim_end().to_string()
    }
}

/// Extract the text content from a misanthropic [`Content`], ignoring
/// non-text blocks.
fn content_to_text(content: &Content) -> String {
    let mut out = String::new();
    for block in content.iter() {
        if let Block::Text { text, .. } = block {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text);
        }
    }
    out
}

/// Convert a misanthropic [`Message`] into one or more [`ChatMessage`]s.
///
/// A single misanthropic message with both text and tool use/results may
/// produce multiple OpenAI messages, because tool results must be separate
/// messages with `role: "tool"`.
fn message_to_chat_messages(msg: &Message) -> Vec<ChatMessage> {
    let mut text_parts = Vec::new();
    let mut image_parts = Vec::new();
    let mut tool_calls = Vec::new();
    let mut tool_results = Vec::new();

    for block in msg.content.iter() {
        match block {
            Block::Text { text, .. } => {
                text_parts.push(text.to_string());
            }
            // It can be all there is of the conversation so far.
            Block::Compaction {
                content: Some(summary),
                ..
            } => {
                text_parts.push(summary.to_string());
            }
            Block::Image { image, .. } => {
                let url = match image {
                    Image::Base64 { media_type, data } => {
                        let mt = match media_type {
                            MediaType::Jpeg => "image/jpeg",
                            MediaType::Png => "image/png",
                            MediaType::Gif => "image/gif",
                            MediaType::Webp => "image/webp",
                        };
                        format!("data:{};base64,{}", mt, data)
                    }
                    Image::Url { url } => url.to_string(),
                    // Only Anthropic can read a Files API reference.
                    Image::File { .. } => continue,
                };
                image_parts.push(ChatContentPart::ImageUrl {
                    image_url: ImageUrl { url, detail: None },
                });
            }
            Block::ToolUse { call } => {
                tool_calls.push(ChatToolCall {
                    id: call.id.to_string(),
                    kind: "function".to_string(),
                    function: ChatFunctionCall {
                        name: call.name.to_string(),
                        arguments: arguments(&call.input),
                    },
                });
            }
            Block::ToolResult { result } => {
                tool_results.push(ChatMessage::from(result));
            }
            // Thought, Document, SearchResult, ContainerUpload and
            // server-tool blocks have no OpenAI chat-completions equivalent
            // in this shim — skip them. Nor has a block nobody here knows.
            Block::Thought { .. }
            | Block::RedactedThought { .. }
            | Block::Compaction { content: None, .. }
            | Block::Document { .. }
            | Block::SearchResult { .. }
            | Block::ContainerUpload { .. }
            | Block::ServerToolUse { .. }
            | Block::WebSearchToolResult { .. }
            | Block::WebFetchToolResult { .. }
            | Block::ToolSearchToolResult { .. }
            | Block::CodeExecutionToolResult { .. }
            | Block::BashCodeExecutionToolResult { .. }
            | Block::TextEditorCodeExecutionToolResult { .. }
            | Block::ToolReference { .. }
            | Block::Fallback { .. }
            | Block::McpToolUse { .. }
            | Block::McpToolResult { .. }
            | Block::McpToolListing { .. }
            | Block::AdvisorToolResult { .. }
            | Block::BrowserState { .. }
            // Its tools are the request's, the same for the whole
            // conversation.
            | Block::ToolAddition { .. }
            | Block::ToolRemoval { .. }
            | Block::Other(_) => {}
        }
    }

    // Tool results become separate messages. First: OpenAI wants them right
    // after the assistant's calls, and the text beside them after.
    let mut messages = tool_results;

    // Build the primary message
    if msg.role == Role::Assistant {
        // OpenAI takes no assistant message with neither. All there was has no
        // place there (thinking, say).
        if text_parts.is_empty() && tool_calls.is_empty() {
            return messages;
        }
        // Assistant: text content + optional tool calls
        let content = if text_parts.is_empty() {
            None
        } else {
            Some(ChatContent::Text(text_parts.join("\n")))
        };
        let calls = if tool_calls.is_empty() {
            None
        } else {
            Some(tool_calls)
        };
        messages.push(ChatMessage {
            role: ChatRole::Assistant,
            content,
            tool_calls: calls,
            tool_call_id: None,
            name: None,
        });
    } else {
        // User: may have text + images
        if !image_parts.is_empty() {
            let mut parts: Vec<ChatContentPart> = text_parts
                .iter()
                .map(|t| ChatContentPart::Text { text: t.clone() })
                .collect();
            parts.extend(image_parts);
            messages.push(ChatMessage {
                role: ChatRole::User,
                content: Some(ChatContent::Parts(parts)),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            });
        } else if !text_parts.is_empty() {
            messages.push(ChatMessage {
                role: role_to_chat_role(msg.role),
                content: Some(ChatContent::Text(text_parts.join("\n"))),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            });
        }
    }

    messages
}

/// Convert a [`ChatMessage`] into a misanthropic [`Message`].
fn chat_message_to_message(msg: ChatMessage) -> Message {
    let mut blocks: Vec<Block> = Vec::new();

    // Text content
    if let Some(content) = msg.content {
        match content {
            ChatContent::Text(text) => {
                if !text.is_empty() {
                    blocks.push(Block::Text {
                        text: Text::from(text),
                        citations: None,
                        cache_control: None,
                    });
                }
            }
            ChatContent::Parts(parts) => {
                for part in parts {
                    match part {
                        ChatContentPart::Text { text } => {
                            blocks.push(Block::Text {
                                text: Text::from(text),
                                citations: None,
                                cache_control: None,
                            });
                        }
                        ChatContentPart::ImageUrl { .. } => {
                            // Image URL conversion back to base64 Block would
                            // require parsing data: URIs — skip for now.
                        }
                    }
                }
            }
        }
    }

    // Tool calls
    if let Some(calls) = msg.tool_calls {
        for call in calls {
            blocks.push(Block::ToolUse {
                call: tool::Use::from(call),
            });
        }
    }

    let role = match msg.role {
        ChatRole::Assistant => Role::Assistant,
        ChatRole::System => Role::System,
        _ => Role::User,
    };

    Message::new(role, Content(blocks))
}

fn role_to_chat_role(role: Role) -> ChatRole {
    match role {
        Role::User => ChatRole::User,
        Role::Assistant => ChatRole::Assistant,
        Role::System => ChatRole::System,
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    /// A summary that opens a conversation is all of what came before it.
    #[test]
    fn a_compaction_is_text() {
        let prompt = Prompt::default()
            .add_message((Role::Assistant, Block::compaction("So far.")))
            .unwrap()
            .add_message((Role::User, "go on"))
            .unwrap();
        let request = ChatCompletionRequest::from(&prompt);
        assert_eq!(request.messages.len(), 2);
        assert!(matches!(
            &request.messages[0].content,
            Some(ChatContent::Text(text)) if text == "So far."
        ));
    }

    /// What Anthropic would show the model is what the request holds: a
    /// turn-scoped note until a later user turn, never an effort-only one.
    #[test]
    fn cleared_notes_are_left_out() {
        use crate::prompt::{ClearAt, Effort, SystemMessage};

        let note = |text: &str| {
            SystemMessage::from(text).clear_at(ClearAt::NextUserMessage)
        };
        let prompt = Prompt::user("hi")
            .add_message(note("old"))
            .unwrap()
            .add_message((Role::Assistant, "yo"))
            .unwrap()
            .add_message(SystemMessage::effort(Effort::Low))
            .unwrap()
            .add_message((Role::User, "go on"))
            .unwrap()
            .add_message(note("new"))
            .unwrap();
        let request = ChatCompletionRequest::from(&prompt);
        let texts: Vec<_> = request
            .messages
            .iter()
            .map(|m| match &m.content {
                Some(ChatContent::Text(text)) => text.as_str(),
                other => panic!("not text: {other:?}"),
            })
            .collect();
        assert_eq!(texts, ["hi", "yo", "go on", "new"]);
    }

    /// Anthropic wants a user turn's tool results first, and so does OpenAI.
    #[test]
    fn tool_results_come_right_after_the_calls() {
        let prompt = Prompt::user("weather?")
            .add_message(
                tool::Use::new("weather", serde_json::Map::new().into())
                    .with_id("call_1"),
            )
            .unwrap()
            .add_message((
                Role::User,
                Content(vec![
                    tool::Result::new("call_1", "Sunny.").into(),
                    "and tomorrow?".into(),
                ]),
            ))
            .unwrap();
        let request = ChatCompletionRequest::from(&prompt);
        let roles: Vec<_> = request.messages.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            [
                ChatRole::User,
                ChatRole::Assistant,
                ChatRole::Tool,
                ChatRole::User
            ]
        );
    }

    /// Server tools are left out. With none but those, so is the list, and
    /// the choice among them.
    #[test]
    fn no_empty_tool_list() {
        use crate::tool::WebSearch;

        let prompt = Prompt::user("hi")
            .add_tool(WebSearch::default())
            .tool_choice(tool::Choice::any());
        let request = ChatCompletionRequest::from(&prompt);
        assert!(request.tools.is_none());
        assert!(request.tool_choice.is_none());

        let method = tool::CustomMethodDef::builder("get_weather")
            .description("Get the weather")
            .schema(serde_json::json!({ "type": "object" }))
            .build()
            .unwrap();
        let request = ChatCompletionRequest::from(&prompt.add_tool(method));
        assert_eq!(request.tools.unwrap().len(), 1);
        assert!(request.tool_choice.is_some());
    }

    /// The bug: with a custom tool left, the choice of a server tool stayed,
    /// though the tool did not.
    #[test]
    fn no_choice_of_a_tool_that_is_left_out() {
        use crate::tool::WebSearch;

        let method = tool::CustomMethodDef::builder("get_weather")
            .description("Get the weather")
            .schema(serde_json::json!({ "type": "object" }))
            .build()
            .unwrap();
        let prompt = Prompt::user("hi")
            .add_tool(WebSearch::default())
            .add_tool(method);
        for (name, is_kept) in [("web_search", false), ("get_weather", true)] {
            let choice = tool::Choice::Method {
                name: name.into(),
                disable_parallel_tool_use: false,
            };
            let request = ChatCompletionRequest::from(
                &prompt.clone().tool_choice(choice),
            );
            assert_eq!(request.tools.unwrap().len(), 1);
            assert_eq!(request.tool_choice.is_some(), is_kept, "{name}");
        }
    }

    /// The bug: it was an assistant message with neither content nor calls,
    /// which OpenAI refuses.
    #[test]
    fn a_turn_of_only_thinking_is_left_out() {
        let thought = Message::new(
            Role::Assistant,
            Content(vec![Block::Thought {
                thought: "hm".into(),
                signature: "s".into(),
            }]),
        );
        assert!(message_to_chat_messages(&thought).is_empty());

        let prompt = Prompt {
            messages: vec![
                Message::new(Role::User, Content::text("a")),
                thought,
                Message::new(Role::User, Content::text("b")),
            ],
            ..Default::default()
        };
        let request = ChatCompletionRequest::from(&prompt);
        assert_eq!(request.messages.len(), 2);
        assert!(request.messages.iter().all(|m| m.role == ChatRole::User));
    }

    /// Arguments that are not a JSON object are not lost, whole or streamed,
    /// and go back as they came.
    #[test]
    fn arguments_are_kept() {
        for (arguments, expected, back) in [
            ("", serde_json::json!({}), "{}"),
            (r#"{"a":1}"#, serde_json::json!({"a": 1}), r#"{"a":1}"#),
            (
                r#"{"path":"/a"#,
                serde_json::json!(r#"{"path":"/a"#),
                r#"{"path":"/a"#,
            ),
            ("null", serde_json::json!("null"), "null"),
            ("[1]", serde_json::json!("[1]"), "[1]"),
            (r#""a""#, serde_json::json!(r#""a""#), r#""a""#),
        ] {
            let call: ChatToolCall =
                serde_json::from_value(serde_json::json!({
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "read", "arguments": arguments },
                }))
                .unwrap();
            assert_eq!(tool::Use::from(call).input, expected);

            let mut acc = ChatStreamAccumulator::new();
            acc.process_chunk(
                serde_json::from_value(serde_json::json!({
                    "choices": [{ "delta": { "tool_calls": [{
                        "index": 0,
                        "id": "call_1",
                        "function": { "name": "read", "arguments": arguments },
                    }]}}],
                }))
                .unwrap(),
            );
            let message = acc.into_message().unwrap();
            assert_eq!(message.tool_use().unwrap().input, expected);

            let messages = message_to_chat_messages(&message);
            let calls = messages[0].tool_calls.as_ref().unwrap();
            assert_eq!(calls[0].function.arguments, back);
        }
    }

    #[test]
    fn simple_prompt_to_chat_request() {
        let prompt = Prompt {
            model: "claude-sonnet-4-20250514".into(),
            messages: vec![Message::new(Role::User, Content::text("Hello"))],
            max_tokens: 1024,
            system: Some(Content::text("You are helpful.")),
            ..Default::default()
        };

        let req = ChatCompletionRequest::from(&prompt);
        assert_eq!(req.model, "claude-sonnet-4-20250514");
        assert_eq!(req.messages.len(), 2);
        assert_eq!(req.messages[0].role, ChatRole::System);
        assert_eq!(req.messages[1].role, ChatRole::User);

        if let Some(ChatContent::Text(t)) = &req.messages[0].content {
            assert_eq!(t, "You are helpful.");
        } else {
            panic!("expected text content");
        }
    }

    #[test]
    fn tool_method_to_chat_tool() {
        let method = tool::CustomMethodDef::builder("get_weather")
            .description("Get the weather")
            .schema(serde_json::json!({
                "type": "object",
                "properties": {
                    "location": { "type": "string" }
                },
                "required": ["location"]
            }))
            .build()
            .unwrap();

        let chat_tool = ChatTool::from(&method);
        assert_eq!(chat_tool.kind, "function");
        assert_eq!(chat_tool.function.name, "get_weather");
        assert_eq!(chat_tool.function.description, "Get the weather");
    }

    #[test]
    fn tool_call_round_trip() {
        let chat_call = ChatToolCall {
            id: "call_123".to_string(),
            kind: "function".to_string(),
            function: ChatFunctionCall {
                name: "get_weather".to_string(),
                arguments: r#"{"location":"Paris"}"#.to_string(),
            },
        };

        let use_block: tool::Use = chat_call.into();
        assert_eq!(use_block.id, "call_123");
        assert_eq!(use_block.name, "get_weather");
        assert_eq!(use_block.input["location"], "Paris");
    }

    #[test]
    fn tool_choice_mapping() {
        let prompt = Prompt {
            model: "test".into(),
            messages: vec![],
            max_tokens: 100,
            tool_choice: Some(tool::Choice::any()),
            ..Default::default()
        };

        let req = ChatCompletionRequest::from(&prompt);
        assert!(matches!(
            req.tool_choice,
            Some(ChatToolChoice::String(ref s)) if s == "required"
        ));
    }

    #[test]
    fn tool_result_to_chat_message() {
        let result =
            tool::Result::new("call_456", Content::text("Sunny, 22°C"));

        let msg = ChatMessage::from(&result);
        assert_eq!(msg.role, ChatRole::Tool);
        assert_eq!(msg.tool_call_id.as_deref(), Some("call_456"));
        if let Some(ChatContent::Text(t)) = &msg.content {
            assert_eq!(t, "Sunny, 22°C");
        } else {
            panic!("expected text");
        }
    }

    /// The format has no error flag, so the text says that a call failed, in a
    /// prompt's message as in a lone result.
    #[test]
    fn a_failed_result_says_so() {
        let ok = tool::Result::new("call_1", "2 files");
        let failed = tool::Result::new("call_1", "no such file").error();
        let says_so = tool::Result::new("call_1", "Error: gone").error();
        let empty = tool::Result::new("call_1", Content(vec![])).error();
        for (result, want) in [
            (ok, "2 files"),
            (failed, "Error: no such file"),
            (says_so, "Error: gone"),
            (empty, "Error:"),
        ] {
            let text = |message: &ChatMessage| match &message.content {
                Some(ChatContent::Text(text)) => text.clone(),
                other => panic!("not text: {other:?}"),
            };
            assert_eq!(text(&ChatMessage::from(&result)), want);
            let turn = Message::from((Role::User, Block::from(result)));
            let messages = message_to_chat_messages(&turn);
            assert_eq!(messages.len(), 1);
            assert_eq!(text(&messages[0]), want);
        }
    }

    #[test]
    fn response_into_message() {
        let resp = ChatCompletionResponse {
            id: "chatcmpl-123".to_string(),
            choices: vec![ChatChoice {
                index: 0,
                message: ChatMessage {
                    role: ChatRole::Assistant,
                    content: Some(ChatContent::Text("Hello!".to_string())),
                    tool_calls: None,
                    tool_call_id: None,
                    name: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            model: "gpt-4".to_string(),
            usage: None,
        };

        let msg = resp.into_message().unwrap();
        assert_eq!(msg.role, Role::Assistant);
        assert_eq!(msg.content.len(), 1);
        if let Some(Block::Text { text, .. }) = msg.content.first() {
            assert_eq!(text.to_string(), "Hello!");
        } else {
            panic!("expected a text block");
        }
    }

    #[test]
    fn response_with_tool_calls() {
        let resp = ChatCompletionResponse {
            id: "chatcmpl-456".to_string(),
            choices: vec![ChatChoice {
                index: 0,
                message: ChatMessage {
                    role: ChatRole::Assistant,
                    content: None,
                    tool_calls: Some(vec![ChatToolCall {
                        id: "call_789".to_string(),
                        kind: "function".to_string(),
                        function: ChatFunctionCall {
                            name: "search".to_string(),
                            arguments: r#"{"query":"rust"}"#.to_string(),
                        },
                    }]),
                    tool_call_id: None,
                    name: None,
                },
                finish_reason: Some("tool_calls".to_string()),
            }],
            model: "test".to_string(),
            usage: None,
        };

        let msg = resp.into_message().unwrap();
        assert_eq!(msg.role, Role::Assistant);
        let tool_use = msg.tool_use().unwrap();
        assert_eq!(tool_use.name, "search");
        assert_eq!(tool_use.input["query"], "rust");
    }

    #[test]
    fn thought_blocks_stripped() {
        let msg = Message::new(
            Role::Assistant,
            Content(vec![
                Block::Thought {
                    thought: "thinking...".into(),
                    signature: "sig".into(),
                },
                Block::Text {
                    text: "Hello!".into(),
                    citations: None,
                    cache_control: None,
                },
            ]),
        );

        let chat_msgs = message_to_chat_messages(&msg);
        assert_eq!(chat_msgs.len(), 1);
        if let Some(ChatContent::Text(t)) = &chat_msgs[0].content {
            assert_eq!(t, "Hello!");
        }
        // No thought in the output
    }

    #[test]
    fn stream_accumulator_text() {
        let mut acc = ChatStreamAccumulator::new();

        acc.process_chunk(ChatCompletionChunk {
            id: "1".into(),
            choices: vec![ChatChunkChoice {
                index: 0,
                delta: ChatDelta {
                    role: Some(ChatRole::Assistant),
                    content: Some("Hello".into()),
                    tool_calls: None,
                },
                finish_reason: None,
            }],
            model: "test".into(),
            usage: None,
        });

        acc.process_chunk(ChatCompletionChunk {
            id: "1".into(),
            choices: vec![ChatChunkChoice {
                index: 0,
                delta: ChatDelta {
                    role: None,
                    content: Some(" world!".into()),
                    tool_calls: None,
                },
                finish_reason: Some("stop".into()),
            }],
            model: "test".into(),
            usage: None,
        });

        assert_eq!(acc.finish_reason(), Some("stop"));
        let msg = acc.into_message().unwrap();
        if let Some(Block::Text { text, .. }) = msg.content.first() {
            assert_eq!(text.to_string(), "Hello world!");
        } else {
            panic!("expected text block");
        }
    }

    #[test]
    fn stream_accumulator_tool_call() {
        let mut acc = ChatStreamAccumulator::new();

        // First chunk: tool call header
        acc.process_chunk(ChatCompletionChunk {
            id: "1".into(),
            choices: vec![ChatChunkChoice {
                index: 0,
                delta: ChatDelta {
                    role: Some(ChatRole::Assistant),
                    content: None,
                    tool_calls: Some(vec![ChatToolCallDelta {
                        index: 0,
                        id: Some("call_abc".into()),
                        kind: Some("function".into()),
                        function: Some(ChatFunctionCallDelta {
                            name: Some("search".into()),
                            arguments: Some(r#"{"qu"#.into()),
                        }),
                    }]),
                },
                finish_reason: None,
            }],
            model: "test".into(),
            usage: None,
        });

        // Second chunk: arguments continuation
        acc.process_chunk(ChatCompletionChunk {
            id: "1".into(),
            choices: vec![ChatChunkChoice {
                index: 0,
                delta: ChatDelta {
                    role: None,
                    content: None,
                    tool_calls: Some(vec![ChatToolCallDelta {
                        index: 0,
                        id: None,
                        kind: None,
                        function: Some(ChatFunctionCallDelta {
                            name: None,
                            arguments: Some(r#"ery":"test"}"#.into()),
                        }),
                    }]),
                },
                finish_reason: Some("tool_calls".into()),
            }],
            model: "test".into(),
            usage: None,
        });

        let msg = acc.into_message().unwrap();
        let tool_use = msg.tool_use().unwrap();
        assert_eq!(tool_use.name, "search");
        assert_eq!(tool_use.input["query"], "test");
    }

    #[test]
    fn empty_accumulator_returns_none() {
        let acc = ChatStreamAccumulator::new();
        assert!(acc.into_message().is_none());
    }

    /// A list as long as the index would be tens of gigabytes.
    #[test]
    fn a_tool_call_may_have_any_index() {
        let chunk = serde_json::from_value(serde_json::json!({
            "choices": [{"delta": {"tool_calls": [
                {"index": u32::MAX, "id": "b", "function": {"name": "last"}},
                {"index": 7, "id": "a", "function": {"name": "first"}},
            ]}}],
        }))
        .unwrap();
        let mut acc = ChatStreamAccumulator::new();
        acc.process_chunk(chunk);

        let message = acc.into_message().unwrap();
        let names: Vec<_> = message
            .content
            .iter()
            .filter_map(|block| match block {
                Block::ToolUse { call } => Some(call.name.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["first", "last"]);
    }

    #[test]
    fn chat_completion_request_serializes() {
        let req = ChatCompletionRequest {
            model: "cogito:14b".to_string(),
            messages: vec![ChatMessage {
                role: ChatRole::User,
                content: Some(ChatContent::Text("hi".to_string())),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            }],
            tools: None,
            tool_choice: None,
            temperature: Some(0.7),
            max_tokens: Some(1024),
            top_p: None,
            stop: None,
            stream: None,
            reasoning_effort: None,
        };

        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["model"], "cogito:14b");
        assert_eq!(json["messages"][0]["role"], "user");
        assert_eq!(json["messages"][0]["content"], "hi");
        assert!(json["temperature"].as_f64().unwrap() > 0.69);
        assert!(json.get("tools").is_none());
    }
}
