use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use super::{AdvisorName, AllowedCaller};
use crate::{model::Model, prompt::message::CacheControl};

/// A version of the [advisor tool], sent as [`Advisor`]'s `type`. Later
/// versions compare greater, and a string converts to one.
///
/// [advisor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/advisor-tool>
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum AdvisorVersion {
    /// `advisor_20260301`.
    #[default]
    #[serde(rename = "advisor_20260301")]
    V20260301,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Custom(Cow<'static, str>),
}

/// Configuration for the [advisor tool] ([`ServerMethodDef::Advisor`]): the
/// prompt's model consults a more capable one mid-turn, which reads the
/// conversation and answers with advice. Needs [`Beta::AdvisorTool`].
///
/// ```
/// use misanthropic::{Id, Prompt, tool::Advisor};
///
/// let prompt = Prompt::default()
///     .model(Id::Haiku45)
///     .add_tool(Advisor::new(Id::Opus48).max_uses(2).max_tokens(2048));
/// ```
///
/// The advice arrives as a [`Block::AdvisorToolResult`], which goes back to
/// the API unchanged. Its tokens are billed at the advisor's rates, only
/// counted in [`Usage::iterations`], and not bounded by
/// [`Prompt::max_tokens`].
///
/// The advisor must be at least as capable as the prompt's model, and as
/// Claude Sonnet 4.6: the docs list [every pair]. The API refuses any other,
/// naming the model.
///
/// [advisor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/advisor-tool>
/// [every pair]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/advisor-tool#model-compatibility>
/// [`ServerMethodDef::Advisor`]: super::ServerMethodDef::Advisor
/// [`Beta::AdvisorTool`]: crate::Beta::AdvisorTool
/// [`Block::AdvisorToolResult`]: crate::prompt::message::Block::AdvisorToolResult
/// [`Usage::iterations`]: crate::response::Usage::iterations
/// [`Prompt::max_tokens`]: crate::Prompt::max_tokens
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Advisor {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: AdvisorVersion,
    /// The fixed tool `name` (`"advisor"`), supplied automatically. Not meant
    /// to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: AdvisorName,
    /// The model that advises.
    pub model: Model,
    /// Maximum number of consultations per turn. See
    /// [`Self::max_uses`](fn@Self::max_uses).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    /// Maximum output of one consultation. See
    /// [`Self::max_tokens`](fn@Self::max_tokens).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Cache the advisor's own prompt. See
    /// [`Self::caching`](fn@Self::caching).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caching: Option<CacheControl>,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](super::ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, enables [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

impl Advisor {
    /// Consult `model`, at the newest [version](AdvisorVersion) this crate
    /// supports (`advisor_20260301`).
    pub fn new(model: impl Into<Model>) -> Self {
        Self {
            version: AdvisorVersion::default(),
            name: AdvisorName,
            model: model.into(),
            max_uses: None,
            max_tokens: None,
            caching: None,
            allowed_callers: None,
            defer_loading: None,
            strict: None,
            cache_control: None,
        }
    }

    /// Set the tool's [version](AdvisorVersion).
    pub fn version(mut self, version: impl Into<AdvisorVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Set the maximum number of consultations per turn, unlimited by
    /// default. One more is a `max_uses_exceeded`
    /// [error](crate::prompt::message::AdvisorToolResultContent::Error),
    /// and the turn goes on.
    pub fn max_uses(mut self, max_uses: u32) -> Self {
        self.max_uses = Some(max_uses);
        self
    }

    /// Set the maximum tokens, thinking included, of [one consultation]: at
    /// least 1024, and 2048 is the docs' advice. The advisor is told of it,
    /// and advice cut short has a `stop_reason` of
    /// [`MaxTokens`](crate::response::StopReason::MaxTokens).
    ///
    /// [one consultation]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/advisor-tool#capping-advisor-output>
    pub fn max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }

    /// [Cache] the advisor's own prompt between consultations, worthwhile
    /// from about three in a conversation. Not to be confused with
    /// [`cache`](Self::cache), a breakpoint in the prompt's tools.
    ///
    /// [Cache]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/advisor-tool#advisor-side-caching>
    pub fn caching(mut self, caching: CacheControl) -> Self {
        self.caching = Some(caching);
        self
    }

    /// Set [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = Some(strict);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        prompt::message::{AdvisorToolResultContent as Advice, Block},
        response::{IterationKind, Message, StopReason},
        tool::{MethodDef, ServerMethodDef},
    };

    /// The configs sent for the captures, as the builder writes them.
    #[test]
    fn definitions_match_the_captured_requests() {
        let short = Advisor::new(crate::Id::Sonnet46)
            .max_tokens(1024)
            .max_uses(1);
        let every = Advisor::new(crate::Id::Sonnet46)
            .caching(CacheControl::ephemeral())
            .strict(false)
            .defer_loading(false)
            .allowed_callers([AllowedCaller::direct()]);
        for (config, wire) in [
            (
                short,
                r#"{"type":"advisor_20260301","name":"advisor","model":"claude-sonnet-4-6","max_tokens":1024,"max_uses":1}"#,
            ),
            (
                every,
                r#"{"type":"advisor_20260301","name":"advisor","model":"claude-sonnet-4-6","caching":{"type":"ephemeral"},"strict":false,"defer_loading":false,"allowed_callers":["direct"]}"#,
            ),
        ] {
            let def: ServerMethodDef = crate::utils::roundtrip(wire);
            assert_eq!(def, ServerMethodDef::Advisor(config.clone()));
            assert_eq!(MethodDef::from(config).name(), "advisor");
        }
        let future = Advisor::new("x").version("advisor_20990101");
        assert!(matches!(future.version, AdvisorVersion::Custom(_)));
        for version in AdvisorVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
    }

    /// Two consultations, `max_uses: 1`: advice, then the error, in one turn
    /// that finishes anyway.
    #[test]
    fn captured_consultations() {
        let message: Message = crate::utils::roundtrip(include_str!(
            "../../test/data/toolsets/advisor_max_uses.response.json"
        ));
        assert_eq!(message.stop_reason, Some(StopReason::EndTurn));
        let advice: Vec<&Advice> = message
            .inner
            .content
            .iter()
            .filter_map(|block| match block {
                Block::AdvisorToolResult { content, .. } => Some(content),
                _ => None,
            })
            .collect();
        let [
            Advice::Result { stop_reason, .. },
            Advice::Error { error_code, .. },
        ] = advice[..]
        else {
            panic!("{advice:?}");
        };
        assert_eq!(*stop_reason, Some(StopReason::EndTurn));
        assert_eq!(error_code, "max_uses_exceeded");
        assert_eq!(advice[1].text(), None);
        assert_eq!(message.inner.unfinished_server_tool_uses().count(), 0);

        // Billed apart, at its own model's rates.
        let steps = message.usage.iterations.as_deref().unwrap();
        let [advisor] = steps
            .iter()
            .filter(|step| step.kind == IterationKind::AdvisorMessage)
            .collect::<Vec<_>>()[..]
        else {
            panic!("{steps:?}");
        };
        assert_eq!(advisor.model, Some(crate::Id::Sonnet46.into()));
        assert_eq!(
            message.usage.output_tokens,
            steps
                .iter()
                .filter(|step| step.kind == IterationKind::Message)
                .map(|step| step.output_tokens)
                .sum::<u64>(),
        );
    }

    /// Advice, and a second turn with it in the history.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_advice_goes_back() {
        use crate::{Beta, Client, Prompt, prompt::message::Role, tool};

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap().beta(Beta::AdvisorTool);
        let mut prompt = Prompt::default()
            .model(crate::Id::Haiku45)
            .add_tool(
                Advisor::new(crate::Id::Sonnet46)
                    .max_uses(1)
                    .max_tokens(1024),
            )
            .tool_choice(tool::Choice::method("advisor"))
            .add_message((
                Role::User,
                "Which is larger, 3 or 5? (Advisor: under 10 words.) Then \
                 answer in one word.",
            ))
            .unwrap();
        let response = crate::utils::retry_transient("advisor", || {
            client.message(&prompt)
        })
        .await
        .unwrap();
        let mut advice =
            response
                .inner
                .content
                .iter()
                .filter_map(|block| match block {
                    Block::AdvisorToolResult { content, .. } => content.text(),
                    _ => None,
                });
        assert!(advice.next().is_some_and(|advice| !advice.is_empty()));

        prompt.push_message(response).unwrap();
        prompt
            .push_message((Role::User, "Thanks. Say bye."))
            .unwrap();
        let prompt = prompt.tool_choice(tool::Choice::none());
        crate::utils::retry_transient("advisor", || client.message(&prompt))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn streams_advice_whole() {
        use crate::stream::{Event, FilterExt, tests::mock_stream_jsonl};
        use futures::StreamExt;

        let events: Vec<_> = mock_stream_jsonl(include_str!(
            "../../test/data/server_tools/advisor_redacted.sse.stream.jsonl"
        ))
        .with_tool_use()
        .collect()
        .await;
        let call = events.iter().position(|event| {
            matches!(event, Ok(Event::ServerToolUse { tool_use })
                if tool_use.name == "advisor")
        });
        let advice = events.iter().position(|event| {
            matches!(event, Ok(Event::ContentBlockStart {
                content_block: Block::AdvisorToolResult {
                    content: Advice::Redacted { encrypted_content, .. }, ..
                }, ..
            }) if !encrypted_content.is_empty())
        });
        assert!(call.is_some() && call < advice, "{events:?}");
    }
}
