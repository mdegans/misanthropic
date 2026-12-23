//! [Async tools] against captures (`test/data/async/`): the shapes of a
//! [`Result`]'s status and the [`Wait`] tool, and which later results
//! [`Prompt::check_turn_order`] takes. The turn-order cases run offline
//! against the verdicts the API gave, and live against the API itself.
//!
//! [Async tools]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tools>
//! [`Result`]: tool::Result
use std::time::Duration;

use crate::{
    Prompt,
    client::AnthropicError,
    prompt::{
        CachedPrompt, Seated, TurnOrderError,
        message::{Block, Content, Message, Role},
    },
    response,
    stream::{ErrorEvent, tests::assembled},
    tool::{
        self, MethodDef, ServerMethodDef, Status, Use, Wait, WaitInput,
        WaitVersion,
    },
    utils::roundtrip,
};

macro_rules! fixture {
    ($path:literal) => {
        include_str!(concat!("../../test/data/", $path))
    };
}

fn request(json: &str) -> Prompt {
    serde_json::from_str(json).unwrap()
}

/// The first call in `response` to the wait tool.
fn wait_call(response: &response::Message) -> &Use {
    response
        .inner
        .content
        .tool_uses()
        .find(|call| Wait::is_call(call))
        .expect("a wait call")
}

/// Bytes written before results had a status (at 1.0.0-alpha.30): a plain
/// one, an error, a cached one, and one read from JSON with no `is_error`.
/// They must not change, or conversations already cached miss.
#[test]
fn a_result_without_a_status_keeps_its_bytes() {
    let before = fixture!("async/results_before_status.json");
    let mut cached = Block::from(tool::Result::new("toolu_3", "cached"));
    cached.cache();
    let external = r#"{"type":"tool_result","tool_use_id":"toolu_4","content":"external"}"#;
    let blocks = Content(vec![
        tool::Result::new("toolu_1", "ok").into(),
        tool::Result::new("toolu_2", "boom").error().into(),
        cached,
        serde_json::from_str(external).unwrap(),
    ]);
    assert_eq!(serde_json::to_string(&blocks).unwrap(), before);

    let read: Content = serde_json::from_str(before).unwrap();
    assert_eq!(read, blocks);
    assert_eq!(serde_json::to_string(&read).unwrap(), before);
}

#[test]
fn every_status_round_trips() {
    for (status, running, error) in [
        (Status::Running, true, false),
        (Status::Completed, false, false),
        (Status::Failed, false, true),
        (Status::Other("paused".into()), false, false),
    ] {
        let name = serde_json::to_value(&status).unwrap();
        let json = format!(
            r#"{{"type":"tool_result","tool_use_id":"toolu_1","content":[{{"type":"text","text":"x"}}],"status":{name},"cache_control":{{"type":"ephemeral"}}}}"#
        );
        let block: Block = roundtrip(&json);
        assert_eq!(serde_json::to_string(&block).unwrap(), json, "the bytes");
        let Block::ToolResult { result } = block else {
            panic!("expected a result")
        };
        assert_eq!(result.status(), Some(&status));
        assert_eq!((result.is_running(), result.is_error()), (running, error));
    }
}

/// The API refuses a block with both fields, whatever their values, so it is
/// refused here rather than read as one of them.
#[test]
fn status_and_is_error_do_not_mix() {
    let both = r#"{"tool_use_id":"toolu_1","content":"x","status":"completed","is_error":false}"#;
    let error = serde_json::from_str::<tool::Result>(both).unwrap_err();
    let captured =
        invalid_request(fixture!("async/status_and_is_error.error.json"));
    let words = "`status` and `is_error` cannot be sent together";
    assert!(error.to_string().contains(words), "{error}");
    assert!(captured.contains(words), "{captured}");

    // The last to be set wins.
    let error = tool::Result::running("toolu_1", "Started.").error();
    assert!(error.is_error() && error.status().is_none());
}

#[test]
fn a_failed_result_always_has_text() {
    let captured = invalid_request(fixture!("async/failed_empty.error.json"));
    assert!(captured.contains("content cannot be empty"), "{captured}");

    let failed = tool::Result::failed("toolu_1", "Job 12 was stopped.");
    assert_eq!(failed.content, Content::text("Job 12 was stopped."));
    assert_eq!(failed.status(), Some(&Status::Failed));
    for blank in ["", " \n"] {
        let failed = tool::Result::failed("toolu_1", blank);
        assert_eq!(
            failed.content,
            Content::text("The call failed. No reason was given.")
        );
    }
}

/// The message of a captured 400.
fn invalid_request(json: &str) -> String {
    match serde_json::from_str::<ErrorEvent>(json).unwrap().error {
        AnthropicError::InvalidRequest { message, .. } => message,
        other => panic!("expected InvalidRequest, got {other:?}"),
    }
}

#[test]
fn captured_errors() {
    for (json, words) in [
        (
            fixture!("async/after_end.error.json"),
            "was sent after the call ended",
        ),
        (
            fixture!("async/repeated.error.json"),
            "each tool_use must have a single result",
        ),
        (
            fixture!("async/no_wait_tool.error.json"),
            "needs an entry for the wait tool",
        ),
    ] {
        let message = invalid_request(json);
        assert!(message.contains(words), "{message}");
    }
}

#[test]
fn wait_tool_wire_shape() {
    let wait = Wait::default().max_wait_seconds(600);
    let json =
        r#"{"type":"wait_20261101","name":"wait","max_wait_seconds":600}"#;
    assert_eq!(serde_json::to_string(&wait).unwrap(), json);

    let def: MethodDef = roundtrip(json);
    assert_eq!(def, wait.clone().into());
    assert_eq!(def, ServerMethodDef::wait(wait).into());
    assert_eq!((def.name(), def.is_cached()), (Wait::NAME, false));
    assert_eq!(Wait::default().version, WaitVersion::V20261101);

    let def: MethodDef = Wait::default().cache_1h().into();
    assert!(def.is_cached());
    // A version this crate doesn't know loads, and is sent back.
    let later: MethodDef =
        roundtrip(r#"{"type":"wait_20990101","name":"wait"}"#);
    assert_eq!(later, Wait::default().version("wait_20990101").into());
    // A custom tool of the same name is not it.
    let custom = r#"{"name":"wait","description":"Wait.","input_schema":{"type":"object","properties":{}}}"#;
    let custom: MethodDef = serde_json::from_str(custom).unwrap();
    assert!(custom.is_custom());
}

#[test]
fn captured_wait_calls() {
    let response: response::Message =
        roundtrip(fixture!("async/wait.response.json"));
    let input = WaitInput::try_from(wait_call(&response)).unwrap();
    assert_eq!(input.timeout, None);

    let response: response::Message =
        roundtrip(fixture!("async/wait_timeout.response.json"));
    let input = WaitInput::try_from(wait_call(&response)).unwrap();
    assert_eq!(input.timeout, Some(Duration::from_secs(90)));

    let streamed = assembled(fixture!("async/wait_timeout.sse.stream.jsonl"));
    let input = WaitInput::try_from(wait_call(&streamed)).unwrap();
    assert_eq!(input.timeout, Some(Duration::from_secs(90)));

    // Asked for 1.5, the model sent a string.
    let response: response::Message =
        roundtrip(fixture!("async/wait_fraction.response.json"));
    let call = wait_call(&response);
    assert_eq!(call.input["timeout_seconds"], "1.5");
    let input = WaitInput::try_from(call).unwrap();
    assert_eq!(input.timeout, Some(Duration::from_millis(1500)));

    for bad in ["-1", "\"soon\"", "1e300", "true"] {
        let json = format!(r#"{{"timeout_seconds":{bad}}}"#);
        assert!(serde_json::from_str::<WaitInput>(&json).is_err(), "{bad}");
    }
}

/// Each captured request, rebuilt with this crate's constructors.
#[test]
fn captured_conversations() {
    let id = "toolu_01R1JvyxmbzvmsRKAo1q5p79";
    let first: Prompt = request(fixture!("requests/async_running.json"));
    first.check_turn_order().unwrap();
    assert_eq!(
        first.tools.as_ref().unwrap()[1],
        Wait::default().max_wait_seconds(600).into()
    );
    let running = tool::Result::running(
        id,
        "Started job 12. The tests are still running.",
    );
    assert_eq!(*first.messages.last().unwrap(), running.into());

    let response: response::Message =
        roundtrip(fixture!("async/wait.response.json"));
    let wait = wait_call(&response).id.clone();
    let base = first.add_message(response).unwrap();
    for (json, outcome) in [
        (
            fixture!("requests/async_late.json"),
            tool::Result::new(id, "Job 12: 227 passed, 1 failed: test_login"),
        ),
        (
            fixture!("requests/async_failed.json"),
            tool::Result::failed(
                id,
                "Job 12: the runner lost its connection. Its outcome is \
                 unknown.",
            ),
        ),
    ] {
        let answers: Content = [
            Block::from(tool::Result::new(wait.clone(), "A result arrived.")),
            outcome.into(),
        ]
        .into_iter()
        .collect();
        let late = base.clone().add_message((Role::User, answers)).unwrap();
        assert_eq!(late, request(json));
    }
    // What the model answered them.
    for json in [
        fixture!("async/late.response.json"),
        fixture!("async/failed.response.json"),
    ] {
        roundtrip::<response::Message>(json);
    }
}

const JOB: &str = "toolu_01R1JvyxmbzvmsRKAo1q5p79";
const WAIT: &str = "toolu_01LLdoW9kqFMmpjbCENX2h4N";

fn job() -> Message {
    let input = serde_json::from_str(r#"{"package":"api"}"#).unwrap();
    Message::from((Role::Assistant, Use::new("run_tests", input).with_id(JOB)))
}

fn wait() -> Message {
    let input = serde_json::from_str("{}").unwrap();
    (Role::Assistant, Use::new("wait", input).with_id(WAIT)).into()
}

fn running() -> tool::Result {
    tool::Result::running(JOB, "Job 12 is still running.")
}

fn user<B: Into<Block>>(blocks: impl IntoIterator<Item = B>) -> Message {
    let blocks: Vec<Block> = blocks.into_iter().map(Into::into).collect();
    (Role::User, Content(blocks)).into()
}

/// What an async case breaks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Breaks {
    Nothing,
    Repeated,
    AfterEnd,
    Lead,
    Unanswered,
}

/// Turns after `run_tests` was called, and the rule they break. The API gave
/// the same verdicts (Haiku 5.5, 2026-12-23): [`the_api_agrees`] asks again.
fn cases() -> Vec<(&'static str, Vec<Message>, Breaks)> {
    use Breaks::*;
    let done = || tool::Result::new(JOB, "Job 12: 228 passed.");
    let waited = || tool::Result::new(WAIT, "A result arrived.");
    let note = || Message::from((Role::Assistant, "Still running."));
    let text = || Block::text("How is it going?");
    vec![
        ("running first", vec![user([running()])], Nothing),
        (
            "late final beside a wait answer",
            vec![user([running()]), wait(), user([waited(), done()])],
            Nothing,
        ),
        (
            "in either order, and the user's text last",
            vec![
                user([running()]),
                wait(),
                user([done().into(), waited().into(), text()]),
            ],
            Nothing,
        ),
        (
            "progress, then failed, after ended turns",
            vec![
                user([running()]),
                note(),
                user([running()]),
                note(),
                user([tool::Result::failed(JOB, "Job 12 was stopped.")]),
            ],
            Nothing,
        ),
        (
            "a user turn between",
            vec![user([running()]), note(), user([text()]), note()]
                .into_iter()
                .chain([user([done()])])
                .collect(),
            Nothing,
        ),
        (
            "a system turn between",
            vec![
                user([running()]),
                (Role::System, "Be terse.").into(),
                note(),
                user([done()]),
            ],
            Nothing,
        ),
        (
            "the id called again after its end",
            vec![
                user([running()]),
                note(),
                user([done()]),
                job(),
                user([running()]),
                note(),
                user([done()]),
            ],
            Nothing,
        ),
        (
            "two first results",
            vec![user([running(), running()])],
            Repeated,
        ),
        (
            "running and final together",
            vec![user([running(), done()])],
            Repeated,
        ),
        (
            "two updates together",
            vec![user([running()]), note(), user([running(), running()])],
            Repeated,
        ),
        (
            "after a late final",
            vec![
                user([running()]),
                note(),
                user([done()]),
                note(),
                user([done()]),
            ],
            AfterEnd,
        ),
        (
            "running after a first final",
            vec![user([done()]), note(), user([running()])],
            AfterEnd,
        ),
        (
            "running after completed",
            vec![
                user([tool::Result::completed(JOB, "Done.")]),
                note(),
                user([running()]),
            ],
            AfterEnd,
        ),
        (
            "text before a late result",
            vec![user([running()]), note(), user([text(), done().into()])],
            Lead,
        ),
        (
            "a wait call unanswered beside a late result",
            vec![user([running()]), wait(), user([done()])],
            Unanswered,
        ),
    ]
}

fn verdict(outcome: Result<(), TurnOrderError>) -> Breaks {
    match outcome {
        Ok(()) => Breaks::Nothing,
        Err(TurnOrderError::RepeatedToolResult { tool_use_id, .. }) => {
            assert_eq!(tool_use_id, JOB);
            Breaks::Repeated
        }
        Err(TurnOrderError::ToolResultAfterEnd { tool_use_id, .. }) => {
            assert_eq!(tool_use_id, JOB);
            Breaks::AfterEnd
        }
        Err(TurnOrderError::ToolResultNotLeading { .. }) => Breaks::Lead,
        Err(TurnOrderError::UnansweredToolUse { .. }) => Breaks::Unanswered,
        Err(other) => panic!("unexpected {other}"),
    }
}

/// Every way to build a conversation agrees on every case.
#[test]
fn late_results_keep_turn_order() {
    for (case, turns, breaks) in cases() {
        let base =
            || Prompt::user("Run the tests.").add_message(job()).unwrap();

        let mut whole = base();
        whole.messages.extend(turns.clone());
        assert_eq!(verdict(whole.check_turn_order()), breaks, "check: {case}");

        let pushed = turns
            .iter()
            .cloned()
            .try_fold(base(), |prompt, turn| prompt.add_message(turn));
        assert_eq!(verdict(pushed.map(drop)), breaks, "push: {case}");

        let mut seated = base();
        let outcome = turns.iter().cloned().try_for_each(|turn| {
            seated.seat(turn, &mut vec![]).map(|seated| {
                assert_eq!(seated, Seated::Appended);
            })
        });
        assert_eq!(verdict(outcome), breaks, "seat: {case}");

        let mut cached = CachedPrompt::cached(base());
        let outcome = turns.into_iter().try_for_each(|turn| {
            cached.push_message(turn)?.cache();
            Ok(())
        });
        assert_eq!(verdict(outcome), breaks, "cached: {case}");
        cached.check_cache().unwrap();
    }
}

/// `seat` merges user turns, which leaves no response between two results: a
/// late one for a call the tail already answers is refused, and the tail
/// kept. One for another call merges.
#[test]
fn a_merge_does_not_separate_two_results() {
    let mut prompt = Prompt::user("Run the tests.")
        .add_message(job())
        .unwrap()
        .add_message(running())
        .unwrap();
    let before = prompt.clone();
    let done = tool::Result::new(JOB, "Job 12: 228 passed.");
    let outcome = prompt.seat(done.clone(), &mut vec![]).map(drop);
    assert_eq!(verdict(outcome), Breaks::Repeated);
    assert_eq!(prompt, before);

    prompt.seat(wait(), &mut vec![]).unwrap();
    let waited = tool::Result::new(WAIT, "A result arrived.");
    prompt.seat(waited, &mut vec![]).unwrap();
    assert_eq!(
        prompt.seat(done.clone(), &mut vec![]).unwrap(),
        Seated::Merged
    );
    prompt.check_turn_order().unwrap();

    prompt
        .seat((Role::Assistant, "Done."), &mut vec![])
        .unwrap();
    prompt.seat((Role::User, "Thanks."), &mut vec![]).unwrap();
    let outcome = prompt.seat(done, &mut vec![]).map(drop);
    assert_eq!(verdict(outcome), Breaks::AfterEnd);
}

/// Computer use's `wait` pauses for `duration` seconds. As the wait tool's
/// input that would be a wait without a limit.
#[test]
fn a_toolset_wait_is_not_the_wait_tool() {
    let input = |json| serde_json::from_str(json).unwrap();
    let call = tool::Use::new("wait", input(r#"{"duration":3}"#))
        .with_toolset_name("computer");
    assert!(!Wait::is_call(&call));
    let error = WaitInput::try_from(&call).unwrap_err().to_string();
    assert!(error.contains("`computer` toolset"), "{error}");
    let other = tool::Use::new("lookup", input("{}"));
    assert!(!Wait::is_call(&other) && WaitInput::try_from(&other).is_err());
    let wait = tool::Use::new("wait", input("{}"));
    assert!(Wait::is_call(&wait));
    assert_eq!(WaitInput::try_from(&wait).unwrap().timeout, None);
}

/// The API: "only when the call's tool is a custom tool". Refused in both ways
/// a result gets on a prompt. A tool can still say it, and `ToolBox` add the
/// toolset's name.
#[test]
fn a_toolset_call_cannot_be_running() {
    let input = serde_json::from_str(r#"{"text":"hi"}"#).unwrap();
    let call = tool::Use::new("type", input)
        .with_id("toolu_1")
        .with_toolset_name("computer");
    let mut running = tool::Result::running("toolu_1", "Typing.");
    running.toolset_name = call.toolset_name.clone();
    let mut prompt = Prompt::user("Go.")
        .add_message((Role::Assistant, call.clone()))
        .unwrap();
    for error in [
        prompt.clone().add_message(running.clone()).unwrap_err(),
        prompt.seat(running, &mut vec![]).unwrap_err(),
    ] {
        assert!(
            matches!(error, TurnOrderError::RunningToolsetCall { .. }),
            "{error}"
        );
    }
    // Ended with a status it is an ordinary answer.
    prompt.push_message(call.failed("No focus.")).unwrap();
}

/// Conversations without a running result pass or fail as they did: a second
/// final result is the API's to refuse, and so is one no call asked for.
#[test]
fn ordinary_results_are_checked_as_before() {
    let done = || tool::Result::new(JOB, "228 passed.");
    for turns in [
        vec![user([done(), done()])],
        vec![
            user([done()]),
            (Role::Assistant, "Done.").into(),
            user([done()]),
        ],
    ] {
        Prompt::user("Run the tests.")
            .add_message(job())
            .unwrap()
            .add_messages(turns)
            .unwrap();
    }
    // Its call and first result went with a compaction, or are on a thread.
    Prompt::default().add_message(done()).unwrap();
    Prompt::default()
        .add_message(running())
        .unwrap()
        .add_message((Role::Assistant, "Still running."))
        .unwrap()
        .add_message(done())
        .unwrap();
}

/// The API's `count_tokens`, which is free and validates a request in full,
/// takes exactly the [`cases`] that break nothing.
#[cfg(feature = "client")]
#[tokio::test]
#[ignore = "requires a real API key (but free: count_tokens only)"]
async fn the_api_agrees() {
    let key = crate::utils::load_api_key().await;
    let client = crate::Client::new(key).unwrap();
    let tools = request(fixture!("requests/async_running.json")).tools;
    for (case, turns, breaks) in cases() {
        let mut prompt = Prompt::user("Run the tests.")
            .model(crate::Id::Haiku55)
            .add_message(job())
            .unwrap();
        prompt.tools = tools.clone();
        prompt.messages.extend(turns);
        let counted = client.count_tokens(&prompt).await;
        assert_eq!(
            counted.is_ok(),
            breaks == Breaks::Nothing,
            "{case}: {counted:?}"
        );
    }
}
