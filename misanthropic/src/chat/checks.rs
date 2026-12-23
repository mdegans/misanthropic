//! Test support: the wire-legality invariants [`Chat`](super::Chat) upholds,
//! written independently of the driver's own bookkeeping, and [`Checked`], a
//! [`Transport`] that asserts them on every request it forwards.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::{
    Prompt, Quirks, Transport, model,
    prompt::message::{Block, Message, Role},
    response::{self, StopReason, TokenCounts},
};

/// The roles of `prompt`'s turns as one letter each (`U`, `A`, `S`) — a
/// compact shape to assert and to print.
pub(crate) fn roles(prompt: &Prompt) -> String {
    prompt
        .messages
        .iter()
        .map(|m| match m.role {
            Role::User => 'U',
            Role::Assistant => 'A',
            Role::System => 'S',
        })
        .collect()
}

/// `prompt`'s turns, one line each, for a failure message.
fn render(prompt: &Prompt) -> String {
    prompt
        .messages
        .iter()
        .map(|m| format!("  {}: {}", m.role, m.content))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `tail` is a turn only the model can follow: anything but an
/// assistant turn, or an assistant turn paused on a server tool or on an
/// unsigned (threshold) compaction. A resumption token stands for a turn that
/// is still the model's, whatever it ends in.
fn awaits_model(prompt: &Prompt, tail: &Message) -> bool {
    has_token(prompt)
        || tail.role != Role::Assistant
        || tail.unfinished_server_tool_uses().next().is_some()
        || matches!(
            tail.content.last(),
            Some(Block::Compaction {
                signature: None,
                ..
            })
        )
}

/// Whether `prompt` continues a paused turn by its token.
fn has_token(prompt: &Prompt) -> bool {
    prompt
        .resumption
        .as_ref()
        .is_some_and(|r| r.token().is_some())
}

/// Assert legal turn order and that no turn is empty — the API rejects an
/// empty turn anywhere but a final assistant prefill, which [`Chat`] never
/// sends.
///
/// [`Chat`]: super::Chat
fn assert_well_formed(prompt: &Prompt) {
    if let Err(error) = prompt.check_turn_order() {
        panic!("illegal turn order: {error}\n{}", render(prompt));
    }
    assert!(
        prompt
            .messages
            .iter()
            .all(|m| !m.content.is_empty() || m.is_directive()),
        "an empty turn:\n{}",
        render(prompt)
    );
}

/// Assert that `prompt` is a request the Messages API accepts, as far as
/// turn placement goes: [well formed](assert_well_formed), a tail the model
/// answers (no prefill, no unanswered client call), and no
/// [`System`](Role::System) turn for a known model without the role. A
/// custom model (a local server) may accept one, so it is not held to that.
pub(crate) fn assert_request_legal(prompt: &Prompt) {
    assert_well_formed(prompt);
    let tail = prompt
        .last_turn()
        .unwrap_or_else(|| panic!("a request with no messages"));
    assert!(
        awaits_model(prompt, tail),
        "the request's tail doesn't await the model:\n{}",
        render(prompt)
    );
    assert!(
        tail.role != Role::Assistant
            || tail.tool_uses().next().is_none()
            // A resumable turn's calls wait until it is over.
            || has_token(prompt),
        "the request's tail carries unanswered client calls:\n{}",
        render(prompt)
    );
    if matches!(prompt.model, model::Model::Anthropic(_))
        && !prompt.model.supports_system_role()
    {
        assert!(
            prompt.messages.iter().all(|m| m.role != Role::System),
            "a system turn sent to {}, which has no system role:\n{}",
            prompt.model,
            render(prompt)
        );
    }
}

/// Assert that the caller can carry on from a `prompt` [`Chat`] handed back
/// (`Ok` or inside a [`chat::Error`]): [well formed](assert_well_formed),
/// with a tail that either awaits the model — so it must be a legal request,
/// which a resumed `Chat` answers first — or takes the caller's next beat.
///
/// [`Chat`]: super::Chat
/// [`chat::Error`]: super::Error
pub(crate) fn assert_handback_legal(prompt: &Prompt) {
    assert_well_formed(prompt);
    let Some(tail) = prompt.last_turn() else {
        return; // nothing yet: any beat may open it
    };
    if awaits_model(prompt, tail) {
        return assert_request_legal(prompt);
    }
    let beat = Message::from((Role::User, "next"));
    if let Err(error) = tail.may_precede_if(&beat, prompt.is_resumable()) {
        panic!("the next beat can't follow the hand-back: {error}");
    }
}

/// Assert that every server tool `prompt`'s tail leaves in flight came
/// from a `pause_turn` response — by that response's `stop_reason`, not the
/// block shape. Any other turn that cuts a server tool short (a refusal, an
/// `end_turn`) must never be seated: nothing would ever answer it.
pub(crate) fn assert_in_flight_paused(
    prompt: &Prompt,
    received: &[response::Message],
) {
    let Some(tail) = prompt.last_turn() else {
        return;
    };
    for id in tail.unfinished_server_tool_uses() {
        let from = received.iter().rev().find(|response| {
            response.inner.content.iter().any(|block| {
                block.server_side_use().is_some_and(|call| call.id == id)
            })
        });
        if let Some(response) = from {
            assert_eq!(
                response.stop_reason,
                Some(StopReason::PauseTurn),
                "server tool `{id}` left in flight by a finished turn:\n{}",
                render(prompt)
            );
        }
    }
}

/// Assert that the caller's next beat may follow `prompt` — what an `Ok`
/// hand-back owes it: [well formed](assert_well_formed), with a tail a user
/// turn may follow (a user tail by merging). Unlike an early stop's, it
/// can't lean on a resume answering the tail first.
pub(crate) fn assert_beat_may_follow(prompt: &Prompt) {
    assert_well_formed(prompt);
    let Some(tail) = prompt.last_turn() else {
        return;
    };
    assert_eq!(
        prompt.unfinished_server_tool_uses(),
        Vec::<&str>::new(),
        "the next beat would come between a server tool and its result:\n{}",
        render(prompt)
    );
    let beat = Message::from((Role::User, "next"));
    if tail.role != Role::User
        && let Err(error) = tail.may_precede_if(&beat, prompt.is_resumable())
    {
        panic!(
            "the next beat can't follow an Ok hand-back: {error}\n{}",
            render(prompt)
        );
    }
}

/// What a [`Checked`] transport saw, in order.
#[derive(Default)]
pub(crate) struct Log {
    /// Every prompt sent, as sent.
    pub(crate) sent: Vec<Prompt>,
    /// Every response received (failed sends have none).
    pub(crate) received: Vec<response::Message>,
    /// The index in `sent` of the prompt each of `received` answers, so a
    /// failed send doesn't shift the pairing.
    pub(crate) answers: Vec<usize>,
    /// The wall time behind each of `received`: its `send`, or the whole
    /// `send_batch` it came back in.
    pub(crate) elapsed: Vec<Duration>,
}

impl Log {
    /// What the received responses are billed, summed — what a
    /// [`track_usage`](super::Chat::track_usage) sink should hold.
    pub(crate) fn usage(&self) -> TokenCounts {
        self.received
            .iter()
            .fold(TokenCounts::default(), |mut sum, r| {
                sum += r.usage.billed();
                sum
            })
    }
}

/// A [`Transport`] that [asserts](assert_request_legal) every request is
/// legal before forwarding it, and logs what went out and came back.
#[derive(Clone)]
pub(crate) struct Checked<T> {
    inner: T,
    log: Arc<Mutex<Log>>,
}

impl<T> Checked<T> {
    pub(crate) fn new(inner: T) -> Self {
        Self {
            inner,
            log: Arc::default(),
        }
    }

    /// The log so far.
    pub(crate) fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().unwrap()
    }
}

impl<T> Checked<T> {
    /// Assert `prompt` is legal, then log it as sent, returning its index
    /// in `sent`.
    fn check(&self, prompt: &Prompt) -> usize {
        assert_request_legal(prompt);
        // Cloned: a failed assertion mustn't poison the log.
        let received = self.log().received.clone();
        assert_in_flight_paused(prompt, &received);
        let mut log = self.log();
        log.sent.push(prompt.clone());
        log.sent.len() - 1
    }
}

/// Every method forwards to the inner transport — a default left in place
/// would test the trait's behavior, not the transport's.
#[async_trait::async_trait]
impl<T: Transport> Transport for Checked<T> {
    type Error = T::Error;

    async fn send(
        &self,
        prompt: &Prompt,
    ) -> Result<response::Message, Self::Error> {
        let index = self.check(prompt);
        let start = Instant::now();
        let response = self.inner.send(prompt).await?;
        let mut log = self.log();
        log.elapsed.push(start.elapsed());
        log.received.push(response.clone());
        log.answers.push(index);
        Ok(response)
    }

    async fn send_batch(
        &self,
        prompts: &[&Prompt],
    ) -> Result<Vec<Result<response::Message, Self::Error>>, Self::Error> {
        let indices: Vec<usize> =
            prompts.iter().map(|prompt| self.check(prompt)).collect();
        let start = Instant::now();
        let responses = self.inner.send_batch(prompts).await?;
        let elapsed = start.elapsed();
        let received = indices
            .into_iter()
            .zip(&responses)
            .filter_map(|(index, r)| Some((index, r.as_ref().ok()?)));
        let mut log = self.log();
        for (index, response) in received {
            log.answers.push(index);
            log.received.push(response.clone());
        }
        let unmatched = log.received.len() - log.elapsed.len();
        log.elapsed.extend(std::iter::repeat_n(elapsed, unmatched));
        Ok(responses)
    }

    async fn models(&self) -> Result<model::Models, Self::Error> {
        self.inner.models().await
    }

    fn quirks(&self) -> Quirks {
        self.inner.quirks()
    }

    fn max_concurrency(&self) -> std::num::NonZeroUsize {
        self.inner.max_concurrency()
    }
}

#[test]
fn checks_catch_illegal_shapes() {
    use crate::tool::Use;

    let panics = |f: &dyn Fn()| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err()
    };
    let user = || Message::from((Role::User, "hi"));
    let mut dangling = Message::from((Role::Assistant, "calling"));
    dangling
        .content
        .push(Use::new("f", serde_json::Value::Null).with_id("a"));

    // A prefill and an unanswered call are hand-back-legal only if the next
    // beat can follow: the prefill can, the dangling call can't.
    let prefill = Prompt::user("hi").add_message((Role::Assistant, "ok"));
    let prefill = prefill.unwrap();
    assert!(panics(&|| assert_request_legal(&prefill)));
    assert_handback_legal(&prefill);

    let unanswered = Prompt {
        messages: vec![user(), dangling],
        ..Prompt::default()
    };
    assert!(panics(&|| assert_request_legal(&unanswered)));
    assert!(panics(&|| assert_handback_legal(&unanswered)));

    // A system tail: a resume answers it, but no beat may follow it.
    let noted = Prompt::user("hi").add_message((Role::System, "note"));
    let noted = noted.unwrap().model(crate::Id::Opus48);
    assert_handback_legal(&noted);
    assert!(panics(&|| assert_beat_may_follow(&noted)));
    assert_beat_may_follow(&prefill);

    // A system turn to a model without one; fine for a custom model.
    let noted = noted.model(crate::Id::Sonnet46);
    assert!(panics(&|| assert_request_legal(&noted)));
    assert_request_legal(&noted.clone().model(crate::Id::Opus48));
    assert_request_legal(&noted.model("local.gguf"));

    // A server tool in flight is legal only from a `pause_turn`.
    let search: Block = serde_json::from_str(include_str!(
        "../../test/data/server_tools/server_tool_use.json"
    ))
    .unwrap();
    let mut turn = crate::prompt::AssistantMessage::text("searching…");
    turn.content.push(search);
    let stopped = |reason| {
        response::Message::builder(model::Model::default(), turn.clone())
            .stop_reason(reason)
            .build()
    };
    let paused = Prompt::user("search").add_message(turn.clone()).unwrap();
    assert_in_flight_paused(&paused, &[stopped(StopReason::PauseTurn)]);
    let refused = [stopped(StopReason::Refusal)];
    assert!(panics(&|| assert_in_flight_paused(&paused, &refused)));

    // An empty turn, even one the order allows.
    let mut empty = Prompt::user("hi");
    empty.messages.push(Message::from((Role::Assistant, "")));
    empty.messages[1].content.clear();
    empty.messages.push(user());
    assert!(panics(&|| assert_request_legal(&empty)));
}

#[test]
fn checked_forwards_every_method() {
    use crate::mock::{self, MockTransport};

    let quirks = Quirks {
        tool_choice_not_respected: true,
        ..Quirks::default()
    };
    let three = std::num::NonZeroUsize::new(3).unwrap();
    let mock = MockTransport::new()
        .with_quirks(quirks)
        .with_concurrency(three)
        .then(mock::text("one"))
        .then(mock::text("two"));
    let checked = Checked::new(mock);
    let prompts = [Prompt::user("a"), Prompt::user("b")];

    let replies = futures::executor::block_on(
        checked.send_batch(&prompts.iter().collect::<Vec<_>>()),
    )
    .unwrap();

    assert_eq!(replies.len(), 2);
    let log = checked.log();
    assert_eq!((log.sent.len(), log.received.len()), (2, 2));
    assert_eq!(log.elapsed.len(), 2, "a wall time per response");
    assert_eq!(log.answers, [0, 1], "each response's prompt");
    assert_eq!(checked.quirks(), quirks);
    assert_eq!(checked.max_concurrency(), three);
}

#[test]
fn checked_pairs_responses_past_a_failed_send() {
    use crate::mock::{self, MockTransport};

    let mock = MockTransport::new()
        .then(mock::text("one"))
        .then(mock::http_error(500, None))
        .then(mock::text("three"));
    let checked = Checked::new(mock);
    let prompts = [Prompt::user("a"), Prompt::user("b"), Prompt::user("c")];

    let sent = prompts
        .iter()
        .map(|prompt| futures::executor::block_on(checked.send(prompt)));
    assert_eq!(sent.filter(Result::is_ok).count(), 2);

    let log = checked.log();
    assert_eq!((log.sent.len(), log.received.len()), (3, 2));
    assert_eq!(log.answers, [0, 2], "the third prompt got the second reply");
}
