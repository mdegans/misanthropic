//! The small methods that nothing in the crate calls: setters, constructors and
//! conversions, as a dependent sees them. Each writes one field, so what can go
//! wrong is that it writes another, or takes the wrong type.
#![cfg(all(
    feature = "batch",
    feature = "browser",
    feature = "computer",
    feature = "json-schema",
    feature = "markdown",
    feature = "mock",
    feature = "partial-eq"
))]

use std::{
    borrow::{Borrow, Cow},
    collections::{HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    time::{Duration, SystemTime},
};

use misanthropic::{
    CachedPrompt, Id, ModelInfo, Prompt, Text, UserProfileId,
    batch::{self, BatchId, BatchResult},
    markdown,
    model::{Capabilities, Lifecycle, Query},
    prompt::{
        Container, Diagnostics, Skill, ToolOffer, ToolTarget,
        context::{ClearInputs, Trigger},
        message::{
            Block, CacheControl, DocumentContent, FetchedDocument, Image,
            ImageTransformations, WebSearchResult, WebSearchToolError,
        },
    },
    response::{
        self, CacheCreation, IncompleteBlock, RefusalCategory,
        ResumptionStatus, ServerToolUsage, Usage,
    },
    skills::SkillInfo,
    stream::Delta,
    tool::{
        BashVersion, Computer, CustomMethodDef, McpToolConfig, McpToolset,
        UserLocation, WebFetch, WebSearch, browser::FormValue,
    },
};
use serde_json::{Value, json};

fn to_json(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[test]
fn model_info_and_query() {
    let at = |secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
    let mut capabilities = Capabilities::default();
    capabilities.batch.supported = true;
    let info = ModelInfo::new(Id::Haiku45, "Claude Haiku 4.5")
        .capabilities(capabilities.clone())
        .created_at(at(1))
        .lifecycle(Lifecycle::Deprecated)
        .deprecated_at(at(2))
        .retires_at(at(3))
        .allowed_fallback_models([Id::Haiku55]);
    assert_eq!(info.capabilities, capabilities);
    assert_eq!(info.created_at, at(1));
    assert_eq!(info.lifecycle.to_string(), "deprecated");
    assert_eq!(info.deprecated_at, Some(at(2)));
    assert_eq!(info.retires_at, Some(at(3)));
    assert_eq!(info.allowed_fallback_models, Some(vec![Id::Haiku55.into()]));
    assert_eq!(info.deprecated_at(None).deprecated_at, None);

    let before = Query::default().before("claude-haiku-5-5");
    let page = misanthropic::page::Query::default().before("claude-haiku-5-5");
    assert_eq!(before, Query::from(page));
    assert_ne!(before, Query::default().after("claude-haiku-5-5"));
}

#[test]
fn an_access_token_and_an_error_code() {
    use misanthropic::{Key, client::ErrorCode, credential::AccessToken};

    let key = Key::bearer("sk-ant-oat01-made-up".into()).unwrap();
    let token = AccessToken::new(key, Duration::from_secs(60)).scope("a b");
    assert_eq!(token.scope.as_deref(), Some("a b"));
    assert_eq!(
        ErrorCode::ThreadFingerprintMismatch.to_string(),
        "thread_fingerprint_mismatch"
    );
}

#[test]
fn ids() {
    let id = UserProfileId::from("uprof_1");
    assert_eq!(UserProfileId::from(&id), id);

    let id = batch::Id::try_from(String::from("order-1")).unwrap();
    assert!(batch::Id::try_from(String::from("not an id")).is_err());
    assert_eq!(id, "order-1");
    assert_eq!(id, *"order-1");
    assert_eq!(AsRef::<str>::as_ref(&id), "order-1");
    assert_eq!(format!("{id:?}"), r#"Id("order-1")"#);

    let meta = batch::Meta::new("msgbatch_1");
    assert_eq!(BatchId::from(meta).as_str(), "msgbatch_1");
    assert_eq!(batch::Stats::default().expired(2).expired, 2);
}

#[test]
fn batch_results() {
    let known = batch::Id::try_from(String::from("known")).unwrap();
    let other = batch::Id::try_from(String::from("other")).unwrap();
    let pending = batch::Pending::new(
        [(known, Prompt::user("a")), (other, Prompt::user("b"))],
        batch::Meta::new("msgbatch_1"),
    );
    let new = json!({"type": "postponed", "until": 3});
    let ready = batch::Ready::new(
        pending,
        [
            (known, BatchResult::Expired),
            (other, serde_json::from_value(new.clone()).unwrap()),
        ],
    );
    let unknown: Vec<_> = ready.iter_unknown().collect();
    assert_eq!(unknown, [(&Prompt::user("b"), &new)]);

    let expired = json!({"type": "expired"});
    assert_eq!(to_json(BatchResult::Expired), expired);
    // The limit is not made up.
    let limit = json!({"type": "too_long"});
    assert!(serde_json::from_value::<BatchResult>(limit).is_err());
}

#[test]
fn containers_and_context() {
    let skill: SkillInfo =
        serde_json::from_str(include_str!("../test/data/skills/created.json"))
            .unwrap();
    let by_ref = Skill::from(&skill);
    assert_eq!(Skill::from(skill.clone()), by_ref);
    assert_eq!(Container::from(skill).skills, [by_ref]);
    assert_eq!(
        to_json(Skill::anthropic("xlsx"))["type"],
        json!("anthropic")
    );

    let names = vec![String::from("search")];
    assert_eq!(ClearInputs::from(names), ClearInputs::from(["search"]));
    assert_eq!(
        to_json(Trigger::input_tokens(5)),
        json!({"type": "input_tokens", "value": 5})
    );

    let mut prompt = CachedPrompt::from(Prompt::user("Hi."));
    prompt.set_diagnostics("msg_1");
    assert_eq!(prompt.diagnostics, Some(Diagnostics::from("msg_1")));
}

#[test]
fn blocks() {
    let found = WebSearchResult::new("https://a.example", "A", "blob")
        .page_age("April 30, 2025");
    assert_eq!(found.url, "https://a.example");
    assert_eq!(found.title, "A");
    assert_eq!(found.encrypted_content, "blob");
    assert_eq!(found.page_age.as_deref(), Some("April 30, 2025"));
    assert_eq!(
        WebSearchToolError::new("unavailable").error_code,
        "unavailable"
    );

    let document: FetchedDocument = serde_json::from_value(json!({
        "type": "document",
        "source": {"type": "text", "media_type": "text/plain", "data": "x"},
    }))
    .unwrap();
    let document = document.title("A page").citations(true);
    let sent = to_json(document);
    assert_eq!(sent["title"], "A page");
    assert_eq!(sent["citations"], json!({"enabled": true}));

    let image = Image::from_url("https://a.example/b.png");
    let how = ImageTransformations::default();
    let Block::Image {
        image: shown,
        transformations,
        cache_control: None,
        ..
    } = Block::image_with(image.clone(), how.clone())
    else {
        unreachable!("it was made as one, without a marker")
    };
    assert_eq!((shown, transformations), (image, Some(how)));

    let text = DocumentContent::from(String::from("words"));
    assert_eq!(to_json(text), json!("words"));

    let mut unknown: Block = serde_json::from_value(json!({
        "type": "hologram", "cache_control": {"type": "ephemeral"},
    }))
    .unwrap();
    let marker = CacheControl::ephemeral();
    let Block::Other(raw) = &mut unknown else {
        unreachable!("this crate doesn't know it")
    };
    assert_eq!(raw.cache_control(), Some(&marker));
}

#[test]
fn a_tool_offer_is_its_name() {
    let by_string = ToolOffer::from(String::from("search"));
    assert_eq!(by_string, ToolOffer::from("search"));
    assert_eq!(by_string.name(), Some("search"));
    assert_eq!(hash_of(&by_string), hash_of(ToolOffer::from("search")));
    assert_ne!(hash_of(&by_string), hash_of(ToolOffer::from("fetch")));

    for (target, name, shown) in [
        (ToolTarget::from("search"), Some("search"), "search"),
        (ToolTarget::mcp_tool("wiki", "read"), None, "wiki/read"),
        (ToolTarget::mcp_toolset("wiki"), None, "wiki/*"),
        (
            ToolTarget::Other(json!({"definition": {"name": "new"}})),
            Some("new"),
            "new",
        ),
        (
            ToolTarget::Other(
                json!({"definition": {"mcp_server_name": "wiki"}}),
            ),
            None,
            "wiki/*",
        ),
        (ToolTarget::Other(json!({"type": "new"})), None, "unknown"),
    ] {
        assert_eq!(target.name(), name, "{shown}");
        assert_eq!(target.to_string(), shown);
    }
    let defined = ToolOffer::from(CustomMethodDef::simple("search", "Look."));
    assert_eq!(defined.name(), Some("search"));
}

#[test]
fn responses() {
    let IncompleteBlock::Thought { thought, .. } =
        IncompleteBlock::thought("Let me")
    else {
        unreachable!("it was made as one")
    };
    assert_eq!(thought, "Let me");
    let IncompleteBlock::ToolUse {
        id,
        name,
        partial_json,
        ..
    } = IncompleteBlock::tool_use("toolu_1", "f", "[1")
    else {
        unreachable!("it was made as one")
    };
    assert_eq!([id, name, partial_json], ["toolu_1", "f", "[1"]);
    let IncompleteBlock::ServerToolUse {
        id,
        name,
        partial_json,
        ..
    } = IncompleteBlock::server_tool_use("srvtoolu_1", "g", "[2")
    else {
        unreachable!("it was made as one")
    };
    assert_eq!([id, name, partial_json], ["srvtoolu_1", "g", "[2"]);

    let status = to_json(ResumptionStatus::available_on_other_model("tok"));
    assert_eq!(status["type"], "available_on_other_model");
    assert!(status.to_string().contains("tok"));

    let created = CacheCreation::default().ephemeral_1h_input_tokens(7);
    assert_eq!(created.ephemeral_1h_input_tokens, 7);
    assert_eq!(created.ephemeral_5m_input_tokens, 0);
    let ran = ServerToolUsage::default()
        .web_fetch_requests(2)
        .tool_search_requests(3);
    assert_eq!(ran.web_fetch_requests, 2);
    assert_eq!(ran.tool_search_requests, Some(3));
    assert_eq!(ran.web_search_requests, 0);
    let usage = Usage::default().inference_geo("us");
    assert_eq!(usage.inference_geo.as_deref(), Some("us"));

    let turn = misanthropic::prompt::AssistantMessage::text("Hi.");
    let missed = response::Diagnostics::from(
        response::KnownCacheMissReason::Unavailable,
    );
    let mut meta = response::Meta::default();
    meta.request_id = Some("req_1".into());
    let message = response::Message::builder(Id::Haiku55, turn)
        .diagnostics(Box::new(missed.clone()))
        .meta(meta.clone())
        .build();
    assert_eq!(message.diagnostics.as_deref(), Some(&missed));
    assert_eq!(message.meta(), &meta);

    // As the API spells them: a dependent may log or count by these.
    for category in [
        "cyber",
        "bio",
        "frontier_llm",
        "reasoning_extraction",
        "general_harms",
        "cryptanalysis",
        "newer_than_this",
    ] {
        let parsed: RefusalCategory =
            serde_json::from_value(json!(category)).unwrap();
        assert_eq!(parsed.to_string(), category);
    }
}

#[test]
fn a_delta_takes_a_signature_if_it_is_a_thought() {
    let thought = |json| serde_json::from_value::<Delta>(json).unwrap();
    let delta = thought(json!({"type": "thinking_delta", "thinking": "Hm."}))
        .with_signature("sig");
    let Delta::Thought { signature, .. } = delta else {
        unreachable!("it was one")
    };
    assert_eq!(signature.as_deref(), Some("sig"));
    let text = thought(json!({"type": "text_delta", "text": "Hi."}));
    assert_eq!(to_json(text.clone().with_signature("sig")), to_json(text));
}

#[test]
fn tools() {
    let blocked = Some(vec![Cow::Borrowed("a.example")]);
    let search = WebSearch::default().blocked_domains(["a.example"]);
    assert_eq!(
        (search.blocked_domains, search.allowed_domains),
        (blocked.clone(), None)
    );
    let fetch = WebFetch::default().blocked_domains(["a.example"]);
    assert_eq!(
        (fetch.blocked_domains, fetch.allowed_domains),
        (blocked, None)
    );

    let place = to_json(
        UserLocation::default()
            .region("California")
            .timezone("America/Los_Angeles"),
    );
    assert_eq!(place["region"], "California");
    assert_eq!(place["timezone"], "America/Los_Angeles");

    let method = |examples: Vec<Value>| {
        CustomMethodDef::builder("f")
            .description("F.")
            .string_param("x", "X.", true)
            .input_examples(examples)
            .unwrap()
            .build()
            .unwrap()
    };
    let example = json!({"x": "y"});
    assert_eq!(
        method(vec![example.clone()]).input_examples,
        Some(vec![example])
    );
    assert_eq!(method(vec![]).input_examples, None);

    let version = BashVersion::default();
    assert_eq!(version.to_string(), version.name());
    assert_eq!(hash_of(&version), hash_of(version.clone()));
    let versions = HashSet::from([version.clone(), version]);
    assert_eq!(versions.len(), 1);

    let toolset = McpToolset::new("wiki").cache_1h();
    assert_eq!(toolset.cache_control, Some(CacheControl::one_hour()));
    assert_eq!(McpToolConfig::default().enabled(false).enabled, Some(false));

    let computer = Computer::new(1024, 768).strict(true);
    assert_eq!(computer.strict, Some(true));
    assert_eq!(FormValue::from("a"), FormValue::from(String::from("a")));
    assert_eq!(to_json(FormValue::from("a")), json!("a"));
}

#[test]
fn text_is_a_string() {
    // By its text, or a map with `Text` keys could not be asked for a `str`.
    let texts = HashSet::from([Text::from(String::from("a"))]);
    assert!(texts.contains("a"));
    let text = Text::from(String::from("b"));
    assert_eq!(Borrow::<str>::borrow(&text), "b");

    let schema = schemars::schema_for!(Text);
    assert_eq!(to_json(schema)["type"], "string");
}

#[test]
fn markdown_options() {
    use pulldown_cmark::HeadingLevel;

    let tables = pulldown_cmark::Options::ENABLE_TABLES;
    let options = markdown::Options::default()
        .with_inner(tables)
        .with_heading_level(HeadingLevel::H2)
        .with_unknown();
    assert_eq!(options.inner, tables);
    assert_eq!(options.heading_level, Some(HeadingLevel::H2));
    assert!(options.unknown);
}

#[test]
fn a_canned_reply_can_say_more() {
    use misanthropic::{Transport, mock};

    let reply = mock::tool_use("f", json!({})).text("Hi.");
    let transport = mock::MockTransport::new().then(reply);
    let prompt = Prompt::user("Hi");
    let sent = futures::executor::block_on(transport.send(&prompt)).unwrap();
    assert!(sent.inner.content.to_string().contains("Hi."));
}
