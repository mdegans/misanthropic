//! [Message threads]: the API keeps a conversation for a few minutes, so each
//! request sends only its new [`messages`]. See [`Prompt::on_thread`], which
//! makes such a request from the full conversation.
//!
//! [Message threads]: <https://platform.claude.com/docs/en/build-with-claude/message-threads>
//! [`messages`]: Prompt::messages

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use super::Prompt;

/// Names a [message thread] by its latest response: the wire has no separate
/// thread id, so this is that [`response::Message::id`]. Each response can be
/// continued once, and the reply brings the next id
/// ([`response::Message::thread`]).
///
/// [message thread]: <https://platform.claude.com/docs/en/build-with-claude/message-threads>
/// [`response::Message::id`]: crate::response::Message::id
/// [`response::Message::thread`]: crate::response::Message::thread
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    derive_more::Display,
)]
#[serde(transparent)]
#[display("{_0}")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ThreadId(Cow<'static, str>);

impl ThreadId {
    /// The id as it is sent.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<T> From<T> for ThreadId
where
    T: Into<Cow<'static, str>>,
{
    fn from(id: T) -> Self {
        Self(id.into())
    }
}

/// Keeps the conversation on the server as a [message thread]
/// ([`Prompt::thread`]). Needs [`Beta::MessageThreads`] on every request of
/// the thread; [`Prompt::on_thread`] picks the variant.
///
/// A thread is best-effort: it lasts about 5 minutes after its latest
/// response, and at most an hour. So keep the full conversation, and replay
/// it when an error says [`thread_lost`].
///
/// # What a thread fixes
///
/// `system` and `tools` are taken from the [`Create`] request. The API
/// refuses a [`Continue`] ([`ErrorCode::ThreadFingerprintMismatch`]) that
/// changes `model`, `tool_choice`, `thinking`, `output_config`,
/// `context_management`, the skills in `container`, `mcp_servers` (but for
/// their tokens), the [automatic cache slot] or the client's set of [`Beta`]
/// flags, or that adds or drops [`fallbacks`]. To change any of these, start
/// a new thread. A [`CachedPrompt`] already freezes most of them.
///
/// # What a thread cannot be combined with
///
/// - [Message Batches], and [token counting]: count the full conversation.
///   (`Client::count_tokens` takes a [`Create`] for it.)
/// - [Compaction on demand], compaction at a token threshold in most forms,
///   and [context editing] except for keeping all thinking.
/// - Organizations with HIPAA readiness or inference hooks. Threads are not
///   eligible for zero data retention.
/// - Other servers that speak this API: one that ignores the field answers a
///   [`Continue`] without the earlier conversation.
///
/// [message thread]: <https://platform.claude.com/docs/en/build-with-claude/message-threads>
/// [Message Batches]: <https://platform.claude.com/docs/en/build-with-claude/batch-processing>
/// [token counting]: <https://platform.claude.com/docs/en/build-with-claude/token-counting>
/// [Compaction on demand]: <https://platform.claude.com/docs/en/build-with-claude/compaction-on-demand>
/// [context editing]: <https://platform.claude.com/docs/en/build-with-claude/context-editing>
/// [`Beta`]: crate::Beta
/// [`Beta::MessageThreads`]: crate::Beta::MessageThreads
/// [`CachedPrompt`]: crate::CachedPrompt
/// [`Create`]: Self::Create
/// [`Continue`]: Self::Continue
/// [automatic cache slot]: Prompt::auto_cache
/// [`fallbacks`]: Prompt::fallbacks
/// [`thread_lost`]: crate::client::Error::thread_lost
/// [`ErrorCode::ThreadFingerprintMismatch`]: crate::client::ErrorCode::ThreadFingerprintMismatch
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Thread {
    /// Start a thread: the request carries the full conversation, and the
    /// response's id names the thread.
    Create,
    /// Continue one: the request carries only the messages since the named
    /// response, and neither `system` nor `tools` (the API refuses them).
    /// Built from a [`ThreadId`].
    #[non_exhaustive]
    Continue {
        /// The thread's latest response.
        previous_message_id: ThreadId,
    },
}

impl From<ThreadId> for Thread {
    fn from(previous_message_id: ThreadId) -> Self {
        Self::Continue {
            previous_message_id,
        }
    }
}

impl Prompt {
    /// Set the [`Thread`] as it is, to start one or, with a [`ThreadId`], to
    /// continue it. Changes nothing else, so to continue a thread leave out
    /// `system`, `tools` and the messages it has. To get such a request from
    /// the whole conversation, use [`Self::on_thread`].
    pub fn thread(mut self, thread: impl Into<Thread>) -> Self {
        self.thread = Some(thread.into());
        self
    }

    /// The request to send for this conversation on a [message thread]: with
    /// the `latest` reply's id, only the messages after that reply; with
    /// `None`, all of it, starting a new thread. `self` stays the full
    /// conversation, so a lost thread is replayed by asking again with
    /// `None`.
    ///
    /// The reply `latest` names must be the last [`Assistant`] turn here:
    /// push each reply before the next turn, and add no assistant turns of
    /// your own while holding an id. (With no assistant turn at all, this
    /// starts a new thread.) A [paused] reply continues with no new message.
    /// While an id is held, edits to `system`, `tools` or earlier messages
    /// are not sent; pass `None` after one. See [`Thread`] for what else a
    /// thread fixes, and what it cannot be combined with.
    ///
    /// ```rust,no_run
    /// # #[cfg(feature = "client")]
    /// use misanthropic::{Beta, Client, Prompt, prompt::message::Role};
    ///
    /// # #[cfg(feature = "client")]
    /// # async fn run(client: Client) -> Result<(), Box<dyn std::error::Error>> {
    /// let client = client.beta(Beta::MessageThreads);
    /// let mut prompt = Prompt::default().system("Be brief.");
    /// let mut thread = None;
    ///
    /// for line in ["My word is plum.", "What is my word?"] {
    ///     prompt.push_message((Role::User, line))?;
    ///     let reply = match client.message(prompt.on_thread(thread)).await {
    ///         Err(e) if e.thread_lost() => {
    ///             client.message(prompt.on_thread(None)).await?
    ///         }
    ///         reply => reply?,
    ///     };
    ///     thread = reply.thread();
    ///     prompt.push_message(reply)?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Prompt caching
    ///
    /// A thread caches nothing by itself. [`auto_cache`], set before the
    /// first request, caches every turn. Markers placed by hand work too: a
    /// request within the limit ([`check_cache`]) stays within it here, as
    /// the ones on `system` and `tools` count on every request of the thread
    /// and the ones on earlier messages do not.
    ///
    /// [message thread]: <https://platform.claude.com/docs/en/build-with-claude/message-threads>
    /// [`Assistant`]: crate::prompt::message::Role::Assistant
    /// [paused]: crate::response::Disposition::Paused
    /// [`auto_cache`]: Prompt::auto_cache
    /// [`check_cache`]: Prompt::check_cache
    pub fn on_thread(&self, latest: Option<ThreadId>) -> Self {
        let last_reply =
            self.messages.iter().rposition(|m| m.role.is_assistant());
        let (Some(id), Some(last_reply)) = (latest, last_reply) else {
            return Self {
                thread: Some(Thread::Create),
                ..self.clone()
            };
        };

        // Every field by name: a new one must be classified here. Only what
        // the API takes from the `Create` request alone is left out.
        Self {
            // In range: `last_reply` is an index, so this is at most the length.
            messages: self.messages[last_reply + 1..].to_vec(),
            system: None,
            tools: None,
            thread: Some(id.into()),
            model: self.model.clone(),
            max_tokens: self.max_tokens,
            metadata: self.metadata.clone(),
            stop_sequences: self.stop_sequences.clone(),
            stream: self.stream,
            temperature: self.temperature,
            tool_choice: self.tool_choice.clone(),
            // Not stored by the API: neither the URLs nor the tokens.
            mcp_servers: self.mcp_servers.clone(),
            top_k: self.top_k,
            top_p: self.top_p,
            thinking: self.thinking,
            // Refused on any request of a thread: sent, so the API says so.
            compaction: self.compaction.clone(),
            context_management: self.context_management.clone(),
            output_config: self.output_config.clone(),
            service_tier: self.service_tier,
            inference_geo: self.inference_geo.clone(),
            billing_policy: self.billing_policy.clone(),
            container: self.container.clone(),
            cache_control: self.cache_control.clone(),
            speed: self.speed.clone(),
            diagnostics: self.diagnostics.clone(),
            fallbacks: self.fallbacks.clone(),
            // Good for a retry of the same request, a `Continue` too: the docs
            // on threads don't name it, so it can change from turn to turn.
            fallback_credit_token: self.fallback_credit_token.clone(),
            // Refused on a `Continue`: likewise.
            resumption: self.resumption.clone(),
            server_timeout_minutes: self.server_timeout_minutes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CachedPrompt,
        prompt::message::{Block, CacheControl, Role},
        response::{self, StopReason},
        tool,
        utils::roundtrip,
    };

    const CREATE: &str =
        include_str!("../../test/data/threads/create.response.json");
    const CONTINUE: &str =
        include_str!("../../test/data/threads/continue.response.json");
    const CONTINUE_SSE: &str =
        include_str!("../../test/data/threads/continue.sse.stream.txt");

    /// The captured conversation's first turn, as its request was built.
    fn first_turn() -> Prompt {
        Prompt::user("My word is plum. Say OK.")
            .system("Reply in five words or fewer.")
            .model(crate::Id::Haiku45)
            .max_tokens(64)
    }

    fn response(json: &str) -> response::Message {
        serde_json::from_str(json).unwrap()
    }

    /// `prompt` is the captured `request`, which spells its content as bare
    /// strings.
    fn assert_sends(prompt: &Prompt, request: &str) {
        assert_eq!(prompt, &serde_json::from_str::<Prompt>(request).unwrap());
    }

    #[test]
    fn builds_the_captured_requests() {
        let mut prompt = first_turn();
        assert_sends(
            &prompt.on_thread(None),
            include_str!("../../test/data/threads/requests/create.json"),
        );

        let reply = response(CREATE);
        let thread = reply.thread();
        assert_eq!(thread.as_ref().unwrap().as_str(), reply.id);
        prompt.push_message(reply).unwrap();
        prompt
            .push_message((Role::User, "What is my word?"))
            .unwrap();

        let request = prompt.on_thread(thread);
        assert_sends(
            &request,
            include_str!("../../test/data/threads/requests/continue.json"),
        );
        // The API refuses these on a continue request, even as `null`.
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json.get("system"), None);
        assert_eq!(json.get("tools"), None);

        // The prompt is still the whole conversation, ready to replay.
        let replay = prompt.on_thread(None);
        assert_eq!(replay.thread, Some(Thread::Create));
        assert_eq!(replay.messages, prompt.messages);
        assert_eq!(replay.system, prompt.system);
        assert_eq!(prompt.thread, None);
    }

    /// The response shape is the usual one, streamed or not, and only the
    /// id changes.
    #[test]
    fn captured_responses_round_trip() {
        for json in [CREATE, CONTINUE] {
            roundtrip::<response::Message>(json);
        }
        // Usage counts the stored conversation, not just what was sent.
        assert!(
            response(CONTINUE).usage.input_tokens
                > response(CREATE).usage.input_tokens
        );

        let streamed = crate::stream::tests::assembled_sse(CONTINUE_SSE);
        assert_eq!(streamed.inner, response(CONTINUE).inner);
        assert_eq!(streamed.thread(), Some(streamed.id.clone().into()));
    }

    #[test]
    fn a_tool_result_is_the_only_new_message() {
        let mut prompt = first_turn();
        prompt
            .push_message((
                Role::Assistant,
                Block::ToolUse {
                    call: tool::Use::new("f", serde_json::Map::new().into())
                        .with_id("toolu_1"),
                },
            ))
            .unwrap();
        prompt
            .push_message((
                Role::User,
                Block::ToolResult {
                    result: tool::Result::new("toolu_1", "done"),
                },
            ))
            .unwrap();
        let request = prompt.on_thread(Some("msg_1".into()));
        assert_eq!(request.messages, prompt.messages[2..]);
    }

    /// A paused turn resumes with `messages: []` (confirmed live).
    #[test]
    fn a_paused_reply_resumes_with_no_messages() {
        let mut reply = response(CREATE);
        reply.stop_reason = Some(StopReason::PauseTurn);
        let mut prompt = first_turn();
        let thread = reply.thread();
        prompt.push_message(reply).unwrap();
        let json = serde_json::to_value(prompt.on_thread(thread)).unwrap();
        assert_eq!(json["messages"], serde_json::Value::Array(vec![]));
        assert_eq!(json["thread"]["type"], "continue");
    }

    /// The prompt can't hold the reply the id names, so nothing says what is
    /// new: send everything rather than repeat it on the thread.
    #[test]
    fn an_id_without_a_reply_starts_a_new_thread() {
        let request = first_turn().on_thread(Some("msg_1".into()));
        assert_eq!(request.thread, Some(Thread::Create));
        assert!(request.system.is_some());
    }

    #[test]
    fn some_replies_end_the_thread() {
        let mut reply = response(CREATE);
        for (stop_reason, resumable) in [
            (Some(StopReason::EndTurn), true),
            (Some(StopReason::StopSequence), true),
            (Some(StopReason::ToolUse), true),
            (Some(StopReason::PauseTurn), true),
            (Some(StopReason::Refusal), false),
            (Some(StopReason::MaxTokens), false),
            (Some(StopReason::ModelContextWindowExceeded), false),
            (Some(StopReason::SchemaEnforcementFailed), false),
            (Some(StopReason::ServerTimeout), false),
            (Some(StopReason::Compaction), false),
            (Some(StopReason::Other("new".into())), false),
            (None, false),
        ] {
            reply.stop_reason = stop_reason.clone();
            assert_eq!(reply.thread().is_some(), resumable, "{stop_reason:?}");
        }
    }

    /// The API stores neither a turn a fallback model wrote nor one with a
    /// compaction, so neither names a thread.
    #[test]
    fn replies_the_api_does_not_store_end_the_thread() {
        for json in [
            include_str!("../../test/data/fallback/answered.docs.json"),
            include_str!(
                "../../test/data/context/compact_threshold.response.json"
            ),
        ] {
            assert_eq!(response(json).thread(), None);
        }
    }

    /// A turn paused with a token continues on its thread, with the token
    /// and no messages.
    #[test]
    fn a_resumable_reply_continues_its_thread() {
        let mut reply = response(CREATE);
        reply.stop_reason = Some(StopReason::MaxTokens);
        reply.stop_details =
            Some(Box::new(response::StopDetails::default().resumption(
                response::ResumptionStatus::Available {
                    token: "TOKEN".into(),
                },
            )));
        let mut prompt = first_turn().resumable();
        assert!(prompt.resume(&reply).unwrap());

        let request = prompt.on_thread(reply.thread());
        assert_eq!(request.thread, Some(Thread::from(reply.thread().unwrap())));
        assert_eq!(request.messages, []);
        let token = crate::prompt::ResumptionToken::from("TOKEN");
        assert_eq!(request.resumption, Some(token.into()));

        // No whole block: nothing on the prompt to name.
        reply.inner.content.0.clear();
        assert_eq!(reply.thread(), None);
    }

    /// A field that isn't the create request's alone is sent on every one.
    #[test]
    fn everything_else_rides_each_request() {
        use crate::prompt::{BillTo, ClearThinking, Diagnostics, Skill, Speed};

        let mut prompt = first_turn()
            .container(Skill::anthropic("xlsx"))
            .context_management(ClearThinking::default().keep_all())
            .fallbacks([crate::Id::Opus5])
            .server_timeout_minutes(15)
            .speed(Speed::Fast)
            .billing_policy(BillTo::Organization)
            .add_mcp_server(tool::McpServer::new("wiki", "https://a.example"))
            .resumable();
        prompt.diagnostics = Some(Diagnostics::default());
        prompt.push_message(response(CREATE)).unwrap();
        let sent = |thread| {
            let json = serde_json::to_value(prompt.on_thread(thread)).unwrap();
            let mut keys: Vec<_> =
                json.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        let mut create = sent(None);
        create.retain(|key| key != "system");
        assert_eq!(sent(Some("msg_1".into())), create);
    }

    /// The fields a thread fixes ride every request, from a frozen prompt
    /// too, and earlier markers are not sent again.
    #[test]
    fn a_cached_prompt_continues_a_thread() {
        let mut prompt = CachedPrompt::cached(first_turn());
        prompt.set_auto_cache().unwrap();
        prompt.push_message(response(CREATE)).unwrap();
        prompt
            .push_message((Role::User, "What is my word?"))
            .unwrap();
        prompt.cache();

        let request = prompt.on_thread(Some("msg_1".into()));
        assert_eq!(request.cache_control, Some(CacheControl::ephemeral()));
        assert_eq!(request.messages.len(), 1);
        assert!(request.messages[0].content.has_cache());
        request.check_cache().unwrap();
        prompt.on_thread(None).check_cache().unwrap();
    }

    #[test]
    fn debug_shows_the_thread() {
        let request = first_turn().on_thread(None);
        assert!(format!("{request:?}").contains("thread: Some(Create)"));
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_thread_continues_and_replays() {
        let client = crate::Client::new(crate::utils::load_api_key().await)
            .unwrap()
            .beta(crate::Beta::MessageThreads);
        let mut prompt = first_turn();
        let reply = client.message(prompt.on_thread(None)).await.unwrap();
        let thread = reply.thread();
        prompt.push_message(reply).unwrap();
        prompt
            .push_message((Role::User, "What is my word?"))
            .unwrap();

        let request = prompt.on_thread(thread);
        let reply = client.message(&request).await.unwrap();
        assert!(reply.to_string().to_lowercase().contains("plum"));

        // Each response can be continued once.
        let error = client.message(&request).await.unwrap_err();
        assert!(error.thread_lost(), "{error}");
        let reply = client.message(prompt.on_thread(None)).await.unwrap();
        assert!(reply.to_string().to_lowercase().contains("plum"));
    }

    /// An empty reply is not seated, so the prompt has no turn for its id to
    /// name: a request that continued from it would repeat the last one.
    #[test]
    fn an_empty_reply_ends_the_thread() {
        let mut reply = response(CREATE);
        reply.inner.content.0.clear();
        for stop_reason in [
            StopReason::EndTurn,
            StopReason::StopSequence,
            StopReason::ToolUse,
        ] {
            reply.stop_reason = Some(stop_reason);
            assert_eq!(reply.thread(), None, "{:?}", reply.stop_reason);
        }
        // A paused one goes on, with nothing new.
        reply.stop_reason = Some(StopReason::PauseTurn);
        assert!(reply.thread().is_some());
    }
}
