//! [`Model`] to use for inference.
//
// Retired `Id` variants (e.g. `Opus41`) are `#[deprecated]` rather than
// deleted, so downstream code referencing them still compiles with a
// warning instead of breaking outright. That means this module's own
// exhaustive matches and `strum::EnumIter` (test-only) reference them too;
// allow it here rather than peppering `#[allow(deprecated)]` at every
// call site. Downstream crates still see the deprecation warning — this
// only silences it within this crate's own definition of `Id`.
#![allow(deprecated)]
use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, de::IntoDeserializer};
use std::time::SystemTime;

use crate::{Page, page, prompt::Effort};

/// All available models, as returned by
/// [`Client::models`](crate::Client::models): a [`Page`] of [`ModelInfo`],
/// so it derefs to a `Vec` and can be collected from an iterator, e.g. to
/// mock a list in a test.
pub type Models = Page<ModelInfo>;

/// Which [`Page`] of the [model list] to fetch: a [`page::Query`], and the
/// [`Lifecycle`] stages to list. [`Client::models_page`] takes either.
///
/// ```rust
/// # use misanthropic::model::{Lifecycle, Query};
/// let retired = Query::default().lifecycle(Lifecycle::Retired).limit(100);
/// ```
///
/// [model list]: <https://platform.claude.com/docs/en/api/models/list>
/// [`Client::models_page`]: crate::Client
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Query {
    /// How many, and from where.
    pub page: page::Query,
    /// The stages to list. When empty, the API lists
    /// [`Active`](Lifecycle::Active) and
    /// [`Deprecated`](Lifecycle::Deprecated) models.
    pub lifecycle: Vec<Lifecycle>,
}

impl Query {
    /// List models in this [stage](Self::lifecycle), and in any added
    /// before.
    pub fn lifecycle(mut self, stage: Lifecycle) -> Self {
        self.lifecycle.push(stage);
        self
    }

    /// Set the number of models per page. See [`page::Query::limit`].
    pub fn limit(mut self, limit: impl Into<Option<u16>>) -> Self {
        self.page = self.page.limit(limit);
        self
    }

    /// Start right after the model with this id. See
    /// [`page::Query::after`].
    pub fn after(mut self, id: impl AsRef<str>) -> Self {
        self.page = self.page.after(id);
        self
    }

    /// End right before the model with this id. See
    /// [`page::Query::before`].
    pub fn before(mut self, id: impl AsRef<str>) -> Self {
        self.page = self.page.before(id);
        self
    }

    /// The same query for the page after `models`, or `None` on the last.
    /// Unlike [`Page::next`], it keeps the stages and the limit.
    ///
    /// ```no_run
    /// # use misanthropic::model::{Lifecycle, Query};
    /// # #[cfg(feature = "client")]
    /// # async fn list(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// let mut query = Some(Query::default().lifecycle(Lifecycle::Retired));
    /// while let Some(asked) = query {
    ///     let models = client.models_page(asked.clone()).await?;
    ///     for info in &models {
    ///         println!("{}: {:?}", info.id, info.retires_at);
    ///     }
    ///     query = asked.next(&models);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn next(mut self, models: &Models) -> Option<Self> {
        self.page.cursor = models.next()?.cursor;
        Some(self)
    }

    /// Set this in `url`'s query string, as [`page::Query`]'s does.
    #[cfg(feature = "client")]
    pub(crate) fn append_to(&self, url: &mut reqwest::Url) {
        self.page.append_to(url);
        const STAGE: &str = "lifecycle[]";
        let stages = self.lifecycle.iter().map(|s| (STAGE, s.name().into()));
        page::set_query(url, &[STAGE], stages);
    }
}

impl From<page::Query> for Query {
    fn from(page: page::Query) -> Self {
        Self {
            page,
            lifecycle: Vec::new(),
        }
    }
}

/// Model information, as returned by [`Client::models`] and
/// [`Client::model`]. See [using the Models API].
///
/// [`Client::models`]: crate::Client::models
/// [`Client::model`]: crate::Client::model
/// [using the Models API]: <https://platform.claude.com/docs/en/models/overview#using-the-models-api>
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelInfo {
    /// Model ID.
    pub id: Model,
    /// Human-readable display name, e.g. `"Claude Opus 4.6"`.
    pub display_name: Cow<'static, str>,
    /// The model [`Line`] it belongs to, if any: what to group models by,
    /// rather than parsing their ids.
    #[serde(default)]
    pub line: Option<Line>,
    /// What the model supports — see [`Capabilities`].
    #[serde(default, deserialize_with = "null_default")]
    pub capabilities: Capabilities,
    /// Maximum number of input tokens the model accepts; `0` when unstated.
    #[serde(default, deserialize_with = "null_default")]
    pub max_input_tokens: u32,
    /// Maximum number of tokens the model can generate in a response; `0`
    /// when unstated.
    #[serde(default, deserialize_with = "null_default")]
    pub max_tokens: u32,
    /// Object-type discriminator. Always [`Kind::Model`] here.
    #[serde(default, rename = "type")]
    pub kind: Kind,
    /// Created at. An RFC 3339 string on the wire; `chrono`, `time` and
    /// `jiff` convert from a [`SystemTime`].
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "crate::json_schema::DateTime")
    )]
    #[serde(with = "crate::timestamp")]
    pub created_at: SystemTime,
    /// Whether the model can still be used — see [`Lifecycle`].
    #[serde(default)]
    pub lifecycle: Lifecycle,
    /// When the model was last deprecated; `None` while it is
    /// [`Active`](Lifecycle::Active).
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<crate::json_schema::DateTime>")
    )]
    #[serde(default, with = "crate::timestamp::option")]
    pub deprecated_at: Option<SystemTime>,
    /// When the model is scheduled to retire, if it is. The date can move,
    /// and one in the past does not mean it has retired:
    /// [`lifecycle`](Self::lifecycle) does.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<crate::json_schema::DateTime>")
    )]
    #[serde(default, with = "crate::timestamp::option")]
    pub retires_at: Option<SystemTime>,
    /// The models a request to this one can name as [fallbacks]; none, if it
    /// can have no fallback. `None` when unstated, as it is unless the client
    /// sends [`Beta::ServerSideFallback`].
    ///
    /// [fallbacks]: crate::Prompt::fallbacks
    /// [`Beta::ServerSideFallback`]: crate::Beta::ServerSideFallback
    // The beta reference has the field and does not mention the flag, without
    // which the API leaves it out (probed 2026-12-23).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_fallback_models: Option<Vec<Model>>,
}

/// `null` as the default: the docs allow it for [`ModelInfo`]'s capabilities
/// and token ceilings, and one such model must not fail a whole list.
fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

impl ModelInfo {
    /// Construction path for tests and inference *providers* — a local engine
    /// advertising itself through [`Transport::models`] rather than
    /// deserializing the `/v1/models` response. Everything not passed
    /// defaults: [`Capabilities::default`], token ceilings `0` (meaning
    /// "unstated" — see [`satisfies`](Self::satisfies)), [`Kind::Model`], no
    /// [`Line`], [`Lifecycle::Active`], and a `created_at` of the Unix epoch
    /// (the provider-side "no date").
    ///
    /// ```rust
    /// # use misanthropic::{Id, ModelInfo, model::Line};
    /// let info = ModelInfo::new(Id::Opus56, "Claude Opus 5.6")
    ///     .line(Line::Opus)
    ///     .max_input_tokens(1_000_000)
    ///     .max_tokens(128_000);
    /// ```
    ///
    /// [`Transport::models`]: crate::Transport::models
    pub fn new(
        id: impl Into<Model>,
        display_name: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            line: None,
            capabilities: Capabilities::default(),
            max_input_tokens: 0,
            max_tokens: 0,
            kind: Kind::default(),
            created_at: SystemTime::UNIX_EPOCH,
            lifecycle: Lifecycle::default(),
            deprecated_at: None,
            retires_at: None,
            allowed_fallback_models: None,
        }
    }

    /// Set the [`line`](Self::line).
    pub fn line(mut self, line: impl Into<Option<Line>>) -> Self {
        self.line = line.into();
        self
    }

    /// Set the [`capabilities`](Self::capabilities).
    pub fn capabilities(mut self, capabilities: Capabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Set [`max_input_tokens`](Self::max_input_tokens).
    pub fn max_input_tokens(mut self, tokens: u32) -> Self {
        self.max_input_tokens = tokens;
        self
    }

    /// Set [`max_tokens`](Self::max_tokens).
    pub fn max_tokens(mut self, tokens: u32) -> Self {
        self.max_tokens = tokens;
        self
    }

    /// Set [`created_at`](Self::created_at).
    pub fn created_at(mut self, at: impl Into<SystemTime>) -> Self {
        self.created_at = at.into();
        self
    }

    /// Set the [`lifecycle`](Self::lifecycle).
    pub fn lifecycle(mut self, lifecycle: Lifecycle) -> Self {
        self.lifecycle = lifecycle;
        self
    }

    /// Set [`deprecated_at`](Self::deprecated_at).
    pub fn deprecated_at(mut self, at: impl Into<Option<SystemTime>>) -> Self {
        self.deprecated_at = at.into();
        self
    }

    /// Set [`retires_at`](Self::retires_at).
    pub fn retires_at(mut self, at: impl Into<Option<SystemTime>>) -> Self {
        self.retires_at = at.into();
        self
    }

    /// Set [`allowed_fallback_models`](Self::allowed_fallback_models).
    pub fn allowed_fallback_models<I>(mut self, models: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<Model>,
    {
        self.allowed_fallback_models =
            Some(models.into_iter().map(Into::into).collect());
        self
    }

    /// Whether this *offered* model (as returned by
    /// [`Client::models`](crate::Client::models)) meets a `requested` spec:
    /// same [`id`](Self::id) and [`kind`](Self::kind), token ceilings at least
    /// as high, and [`Capabilities::satisfies`] for the rest.
    /// The rest ([`display_name`](Self::display_name), [`line`](Self::line),
    /// [`lifecycle`](Self::lifecycle), the dates and the fallbacks) is
    /// ignored.
    ///
    /// A `requested` token ceiling of `0` means "no requirement"; an *offered*
    /// `0` (e.g. an older response that omitted the field) meets only a `0`
    /// request — the conservative call.
    pub fn satisfies(&self, requested: &ModelInfo) -> bool {
        self.id == requested.id
            && self.kind == requested.kind
            && requested.max_input_tokens <= self.max_input_tokens
            && requested.max_tokens <= self.max_tokens
            && self.capabilities.satisfies(&requested.capabilities)
    }
}

/// Object-type discriminator on a [`ModelInfo`]. Always [`Kind::Model`] for the
/// `/v1/models` endpoint.
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ModelKind"))]
pub enum Kind {
    /// A model.
    #[default]
    Model,
}

/// The line a [`ModelInfo`] belongs to: `opus` for both Claude Opus 4.5 and
/// Claude Opus 5.6.
#[derive(
    Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ModelLine"))]
pub enum Line {
    /// Haiku, the fastest and cheapest.
    Haiku,
    /// Sonnet, between Haiku and Opus.
    Sonnet,
    /// Opus.
    Opus,
    /// Fable, above Opus in capability.
    Fable,
    /// Mythos: Fable for approved organizations.
    Mythos,
    /// A line this crate doesn't know, by its wire name.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

impl Line {
    /// The wire name, e.g. `"opus"`.
    pub fn name(&self) -> &str {
        match self {
            Self::Haiku => "haiku",
            Self::Sonnet => "sonnet",
            Self::Opus => "opus",
            Self::Fable => "fable",
            Self::Mythos => "mythos",
            Self::Other(name) => name,
        }
    }
}

impl std::fmt::Display for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Where a [`ModelInfo`] is in its life. See [model deprecations].
///
/// [model deprecations]: <https://platform.claude.com/docs/en/about-claude/model-deprecations>
#[derive(
    Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ModelLifecycle"))]
pub enum Lifecycle {
    /// Available, and not scheduled for retirement.
    #[default]
    Active,
    /// Still callable by organizations that already use it, but headed for
    /// retirement: see [`ModelInfo::retires_at`].
    Deprecated,
    /// Gone: requests that name it fail. [`Client::models`] does not list
    /// these; a [`Query`] for this stage does.
    ///
    /// [`Client::models`]: crate::Client::models
    Retired,
    /// A stage this crate doesn't know, by its wire name.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

impl Lifecycle {
    /// The wire name, e.g. `"active"`.
    pub fn name(&self) -> &str {
        match self {
            Self::Active => "active",
            Self::Deprecated => "deprecated",
            Self::Retired => "retired",
            Self::Other(name) => name,
        }
    }
}

impl std::fmt::Display for Lifecycle {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Whether a single model [`Capability`] is supported — the leaf node of the
/// [`Capabilities`] tree, a bare `{ "supported": bool }`.
///
/// Compares against `bool` for sugar, so `caps.pdf_input == true` reads
/// straight through to [`supported`](Self::supported). A `null` reads as
/// unsupported.
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(from = "Option<CapabilityRepr>")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Capability {
    /// Whether the capability is supported.
    pub supported: bool,
}

/// [`Capability`] as the wire sends it, or `null`: the docs allow that for a
/// context-management strategy or an effort level.
#[derive(Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "Capability", inline))]
struct CapabilityRepr {
    /// Whether the capability is supported.
    supported: bool,
}

impl From<Option<CapabilityRepr>> for Capability {
    fn from(repr: Option<CapabilityRepr>) -> Self {
        repr.is_some_and(|repr| repr.supported).into()
    }
}

impl From<bool> for Capability {
    fn from(supported: bool) -> Self {
        Self { supported }
    }
}

impl From<Capability> for bool {
    fn from(c: Capability) -> Self {
        c.supported
    }
}

impl PartialEq<bool> for Capability {
    fn eq(&self, other: &bool) -> bool {
        self.supported == *other
    }
}

impl PartialEq<Capability> for bool {
    fn eq(&self, other: &Capability) -> bool {
        *self == other.supported
    }
}

impl Capability {
    /// Whether this *offered* capability meets `requested` — the boolean
    /// implication `requested ⟹ self`. A capability the requester didn't ask
    /// for (`requested` unsupported) imposes no constraint.
    pub fn satisfies(&self, requested: &Capability) -> bool {
        self.supported || !requested.supported
    }
}

/// Whether `offered` meets every entry `requested` marks supported: each such
/// key must be present and supported in `offered`. Keys the requester didn't
/// ask for impose nothing. The leaf rule behind the map-bearing capabilities
/// ([`CompactionSupport`], [`ContextManagement`], [`EffortSupport`],
/// [`ServerToolSupport`], [`ThinkingSupport`]).
fn map_satisfies<K: Ord>(
    offered: &BTreeMap<K, Capability>,
    requested: &BTreeMap<K, Capability>,
) -> bool {
    requested.iter().all(|(key, want)| {
        !want.supported || offered.get(key).is_some_and(|have| have.supported)
    })
}

/// What a [`ModelInfo`] supports, from the `capabilities` field of the
/// `/v1/models` response.
///
/// Every field defaults to unsupported (or, for
/// [`compaction`](Self::compaction), unstated) when absent, and unknown future
/// capabilities are ignored on deserialization — mirroring the forward-compat
/// stance of [`Model::Other`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Capabilities {
    /// [Async tools] support: the [`Wait`](crate::tool::Wait) tool, a
    /// [running](crate::tool::Result::running) tool result, and later results
    /// for the same call.
    ///
    /// [Async tools]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tools>
    #[serde(default)]
    pub async_tools: Capability,
    /// [Message Batches](crate::Client::batch) support.
    #[serde(default)]
    pub batch: Capability,
    /// Citations support.
    #[serde(default)]
    pub citations: Capability,
    /// Whether code the model runs can call the request's other tools, as in
    /// [programmatic tool calling]. Support for the code execution tool
    /// itself is `code_execution` in [`server_tools`](Self::server_tools).
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    #[serde(default)]
    pub code_execution: Capability,
    /// Support for [compaction] on request, and its types. `None` when
    /// unstated, as it is unless the client sends [`Beta::CompactOnDemand`].
    ///
    /// [compaction]: crate::Prompt::compaction
    /// [`Beta::CompactOnDemand`]: crate::Beta::CompactOnDemand
    // As `ModelInfo::allowed_fallback_models`: the flag is undocumented here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionSupport>,
    /// Context-management (context editing) support and its strategies.
    #[serde(default)]
    pub context_management: ContextManagement,
    /// Reasoning-[`effort`](crate::prompt::Effort) support, per level.
    #[serde(default)]
    pub effort: EffortSupport,
    /// Image input support.
    #[serde(default)]
    pub image_input: Capability,
    /// PDF input support.
    #[serde(default)]
    pub pdf_input: Capability,
    /// [Server tool](crate::tool::ServerMethodDef) support, per tool.
    #[serde(default)]
    pub server_tools: ServerToolSupport,
    /// Structured-output support.
    #[serde(default)]
    pub structured_outputs: Capability,
    /// Extended-[`thinking`](crate::prompt::Thinking) support and its types.
    #[serde(default)]
    pub thinking: ThinkingSupport,
}

impl Capabilities {
    /// Whether this *offered* set meets `requested` — every capability the
    /// requester asked for is offered, per [`Capability::satisfies`] (and the
    /// per-strategy/level/type subset checks for the map-bearing ones).
    /// Capabilities the requester didn't ask for impose nothing.
    pub fn satisfies(&self, requested: &Capabilities) -> bool {
        self.async_tools.satisfies(&requested.async_tools)
            && self.batch.satisfies(&requested.batch)
            && self.citations.satisfies(&requested.citations)
            && self.code_execution.satisfies(&requested.code_execution)
            && requested.compaction.as_ref().is_none_or(|requested| {
                self.compaction
                    .as_ref()
                    .unwrap_or(&CompactionSupport::default())
                    .satisfies(requested)
            })
            && self
                .context_management
                .satisfies(&requested.context_management)
            && self.effort.satisfies(&requested.effort)
            && self.image_input.satisfies(&requested.image_input)
            && self.pdf_input.satisfies(&requested.pdf_input)
            && self.server_tools.satisfies(&requested.server_tools)
            && self
                .structured_outputs
                .satisfies(&requested.structured_outputs)
            && self.thinking.satisfies(&requested.thinking)
    }
}

/// Compaction support — the `compaction` capability.
///
/// The API reports a flag per type of compaction (`summarize`), kept as an
/// untyped map so new types don't break parsing.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CompactionSupport {
    /// Whether compaction is supported at all.
    #[serde(default)]
    pub supported: bool,
    /// Supported types, keyed by their API name.
    #[serde(flatten)]
    pub types: BTreeMap<String, Capability>,
}

impl CompactionSupport {
    /// Whether this *offered* support meets `requested`: the top-level flag
    /// follows `requested ⟹ self`, and every [type](Self::types) the
    /// requester asked for must be offered (see `map_satisfies`).
    pub fn satisfies(&self, requested: &CompactionSupport) -> bool {
        (self.supported || !requested.supported)
            && map_satisfies(&self.types, &requested.types)
    }
}

/// Context-management support — the `context_management` capability.
///
/// Beyond the top-level [`supported`](Self::supported) flag, the API reports a
/// flag per strategy (e.g. `clear_tool_uses_20250919`, `compact_20260112`).
/// These are date-versioned and open-ended, so they are kept as an untyped map
/// rather than an enum.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ContextManagement {
    /// Whether context management is supported at all.
    #[serde(default)]
    pub supported: bool,
    /// Supported strategies, keyed by their API name.
    #[serde(flatten)]
    pub strategies: BTreeMap<String, Capability>,
}

impl ContextManagement {
    /// Whether this *offered* support meets `requested`: the top-level flag
    /// follows `requested ⟹ self`, and every [strategy](Self::strategies) the
    /// requester asked for must be offered (see `map_satisfies`).
    pub fn satisfies(&self, requested: &ContextManagement) -> bool {
        (self.supported || !requested.supported)
            && map_satisfies(&self.strategies, &requested.strategies)
    }
}

/// Reasoning-[`effort`](crate::prompt::Effort) support — the `effort`
/// capability.
///
/// The API reports a flag per level (`low`, `medium`, `high`, `xhigh`,
/// `max`), kept as a map so new levels don't break parsing.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct EffortSupport {
    /// Whether configurable effort is supported at all.
    #[serde(default)]
    pub supported: bool,
    /// Supported levels, keyed by [`Effort`]. Levels this crate doesn't know
    /// land in [`Effort::Other`] rather than breaking the parse.
    #[serde(flatten)]
    pub levels: BTreeMap<Effort, Capability>,
}

impl EffortSupport {
    /// Whether this *offered* support meets `requested`: the top-level flag
    /// follows `requested ⟹ self`, and every [level](Self::levels) the
    /// requester asked for must be offered (see `map_satisfies`).
    pub fn satisfies(&self, requested: &EffortSupport) -> bool {
        (self.supported || !requested.supported)
            && map_satisfies(&self.levels, &requested.levels)
    }
}

/// [Server tool](crate::tool::ServerMethodDef) support — the `server_tools`
/// capability. An organization can still have a supported tool turned off.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ServerToolSupport {
    /// Whether at least one server tool is supported.
    #[serde(default)]
    pub supported: bool,
    /// Supported tools (`code_execution`, `web_search`), keyed by name:
    /// whether the model takes at least one version of the tool.
    #[serde(flatten)]
    pub tools: BTreeMap<String, Capability>,
}

impl ServerToolSupport {
    /// Whether this *offered* support meets `requested`: the top-level flag
    /// follows `requested ⟹ self`, and every [tool](Self::tools) the
    /// requester asked for must be offered (see `map_satisfies`).
    pub fn satisfies(&self, requested: &ServerToolSupport) -> bool {
        (self.supported || !requested.supported)
            && map_satisfies(&self.tools, &requested.tools)
    }
}

/// Extended-[`thinking`](crate::prompt::Thinking) support — the `thinking`
/// capability.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ThinkingSupport {
    /// Whether extended thinking is supported.
    #[serde(default)]
    pub supported: bool,
    /// The `type`s of [`Thinking`](crate::prompt::Thinking) the model accepts
    /// (`adaptive`, `enabled`, `disabled`, `between_tools`), keyed by name.
    #[serde(default)]
    pub types: BTreeMap<String, Capability>,
}

impl ThinkingSupport {
    /// Whether this *offered* support meets `requested`: the top-level flag
    /// follows `requested ⟹ self`, and every [type](Self::types) the requester
    /// asked for must be offered (see `map_satisfies`).
    pub fn satisfies(&self, requested: &ThinkingSupport) -> bool {
        (self.supported || !requested.supported)
            && map_satisfies(&self.types, &requested.types)
    }
}

/// The model to use for inference — a known Anthropic [`Id`], or a custom id
/// string for a model this crate doesn't enumerate.
#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "snake_case", untagged)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
// Inline (here and on `Id`): neither recurses, and a record that names a
// model carries it in a schema with no `$ref`.
#[cfg_attr(feature = "json-schema", schemars(inline))]
pub enum Model {
    /// Anthropic model.
    Anthropic(Id),
    /// A model this crate has no [`Id`] for, by its name: a newer one, or one
    /// of another server.
    Other(Cow<'static, str>),
}

impl Model {
    /// The model's wire id — the canonical string the API expects (e.g.
    /// `claude-opus-4-8`). For a known [`Anthropic`](Self::Anthropic) model this
    /// delegates to [`Id::name`]; for a [`Other`](Self::Other) model it is the
    /// caller-provided string verbatim.
    pub fn name(&self) -> &str {
        match self {
            Model::Anthropic(id) => id.name(),
            Model::Other(name) => name,
        }
    }

    /// Whether this model accepts a mid-conversation [`System`] turn — a
    /// [`Role::System`] message *within* the `messages` array, distinct from the
    /// top-level [`Prompt::system`] field. `true` only for the models seen to
    /// honor one: [`Opus48`](Id::Opus48), [`Fable5`](Id::Fable5),
    /// [`Mythos5`](Id::Mythos5), and Opus 5, Haiku 5.5, and the later Opus,
    /// Sonnet and Fable models, but not Sonnet 5. It is `false` for
    /// [`Other`](Self::Other), and for newer models that Anthropic documents
    /// as supported but that aren't verified here yet. More models may return
    /// `true` in a later release.
    ///
    /// Used by [`Prompt::resolve_role`](crate::Prompt::resolve_role) to seat a
    /// pushed [`Notification`](crate::tool::Notification) at a role the model
    /// understands.
    ///
    /// [`System`]: crate::prompt::message::Role::System
    /// [`Role::System`]: crate::prompt::message::Role::System
    /// [`Prompt::system`]: crate::Prompt::system
    pub fn supports_system_role(&self) -> bool {
        // Fable 5 verified live 2026-06-11 (placement grammar enforced, turn
        // honored); Mythos 5 is the same underlying model.
        //
        // Opus 5 verified live 2026-07-25 (honored the system turn). Sonnet 5
        // is deliberately absent and the check matters: it does *not* 400 the
        // way Sonnet 4.6 does ("role 'system' is not supported on this
        // model") — it returns 200 and silently ignores the turn, answering
        // the preceding user message instead. There is no wire signal to
        // detect that, so this gate is the only thing standing between a
        // caller and an instruction that vanishes.
        //
        // Opus, Sonnet and Haiku 5.5, Opus and Sonnet 5.6, and Fable 5.1 and
        // 5.2 verified live 2026-12-30: each honored the turn 3 times of 3,
        // where Sonnet 5, asked the same, ignored one.
        //
        // Mythos 5.1 and 5.2 aren't verified, so they stay out until probed: a
        // false `true` loses an instruction silently, a false `false` only
        // seats it as a user turn.
        matches!(
            self,
            Model::Anthropic(
                Id::Opus48
                    | Id::Opus5
                    | Id::Opus55
                    | Id::Opus56
                    | Id::Sonnet55
                    | Id::Sonnet56
                    | Id::Haiku55
                    | Id::Fable5
                    | Id::Fable51
                    | Id::Fable52
                    | Id::Mythos5
            )
        )
    }

    /// Pick the first of `preferred` [`Role`]s this model supports, for seating
    /// a pushed [`Notification`](crate::tool::Notification). Only
    /// [`Role::System`] is capability-gated (see
    /// [`supports_system_role`](Self::supports_system_role)); [`User`] and
    /// [`Assistant`] are always available. An empty list (or one whose every
    /// entry is unsupported) falls back to [`User`].
    ///
    /// [`Prompt::resolve_role`](crate::Prompt::resolve_role) delegates here.
    ///
    /// [`Role`]: crate::prompt::message::Role
    /// [`Role::System`]: crate::prompt::message::Role::System
    /// [`User`]: crate::prompt::message::Role::User
    /// [`Assistant`]: crate::prompt::message::Role::Assistant
    pub fn resolve_role(
        &self,
        preferred: &[crate::prompt::message::Role],
    ) -> crate::prompt::message::Role {
        use crate::prompt::message::Role;
        preferred
            .iter()
            .copied()
            .find(|role| match role {
                Role::User | Role::Assistant => true,
                Role::System => self.supports_system_role(),
            })
            .unwrap_or(Role::User)
    }
}

impl std::fmt::Display for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl<T> From<T> for Model
where
    T: Into<Cow<'static, str>>,
{
    fn from(name: T) -> Self {
        let name = name.into();
        let id: Result<Id, serde::de::value::Error> =
            Id::deserialize(name.as_ref().into_deserializer());
        id.map_or(Model::Other(name), Model::Anthropic)
    }
}

impl From<Id> for Model {
    fn from(value: Id) -> Self {
        Model::Anthropic(value)
    }
}

impl PartialEq<Id> for Model {
    fn eq(&self, other: &Id) -> bool {
        match self {
            Model::Anthropic(model) => model == other,
            Model::Other(s) => s.as_ref() == other.name(),
        }
    }
}

impl<S> PartialEq<S> for Model
where
    S: AsRef<str>,
{
    fn eq(&self, other: &S) -> bool {
        match self {
            Model::Anthropic(model) => model.name() == other.as_ref(),
            Model::Other(s) => s.as_ref() == other.as_ref(),
        }
    }
}

impl Default for Model {
    fn default() -> Self {
        Model::Anthropic(Id::default())
    }
}

/// A known Anthropic model id — the canonical wire id strings (e.g.
/// `claude-opus-4-8`). The [`Anthropic`](Model::Anthropic) arm of [`Model`].
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Deserialize,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "ModelId", inline))]
#[non_exhaustive]
pub enum Id {
    // ── Claude 3.x ───────────────────────────────────────────────────────
    // Gone from `/v1/models`, which lists deprecated models too: see
    // `test/data/models/list.response.json`.
    /// Sonnet 3.7 (latest). Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-7-sonnet-latest")]
    Sonnet37,
    /// Sonnet 3.7 2025-02-19. Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-7-sonnet-20250219")]
    Sonnet37_20250219,
    /// Sonnet 3.5 (latest). Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-5-sonnet-latest")]
    Sonnet35,
    /// Sonnet 3.5 2024-06-20. Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-5-sonnet-20240620")]
    Sonnet35_20240620,
    /// Sonnet 3.5 2024-10-22. Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-5-sonnet-20241022")]
    Sonnet35_20241022,
    /// Opus 3.0 (latest). Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-opus-latest")]
    Opus30,
    /// Opus 3.0 2024-02-29. Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-opus-20240229")]
    Opus30_20240229,
    /// Haiku 3.5 (latest). Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-5-haiku-latest")]
    Haiku35,
    /// Haiku 3.5 2024-10-22. Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-3-5-haiku-20241022")]
    Haiku35_20241022,
    /// Haiku 3.0 2024-03-07. Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(
        rename = "claude-3-haiku-20240307",
        alias = "claude-3-haiku-latest"
    )]
    Haiku30,

    // ── Claude 4.x ───────────────────────────────────────────────────────
    /// Opus 4.1 2025-08-05. Retired on Anthropic's API (2026-08-05).
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-opus-4-1-20250805")]
    Opus41_20250805,
    /// Opus 4.1 (latest). Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-opus-4-1")]
    Opus41,
    /// Haiku 4.5 2025-10-01
    #[serde(rename = "claude-haiku-4-5-20251001")]
    Haiku45_20251001,
    /// Haiku 4.5 (latest).
    #[serde(rename = "claude-haiku-4-5")]
    Haiku45,
    /// Sonnet 4.5 2025-09-29. Retired on Anthropic's API (2026-11-30);
    /// Anthropic recommends [`Sonnet56`](Self::Sonnet56) in its place.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-sonnet-4-5-20250929")]
    Sonnet45_20250929,
    /// Sonnet 4.5 (latest). Retired.
    #[deprecated(
        since = "1.0.0",
        note = "retired on Anthropic's API. Another platform may still serve \
                the model: pass its id there as a string, as the spelling \
                may differ"
    )]
    #[serde(rename = "claude-sonnet-4-5")]
    Sonnet45,
    /// Opus 4.5 2025-11-01. Deprecated: Anthropic retires it on 2027-01-22,
    /// and recommends [`Opus56`](Self::Opus56) or
    /// [`Opus55`](Self::Opus55) in its place.
    #[serde(rename = "claude-opus-4-5-20251101")]
    Opus45_20251101,
    /// Opus 4.5 (latest). Deprecated, as [`Self::Opus45_20251101`] is.
    #[serde(rename = "claude-opus-4-5")]
    Opus45,
    /// Sonnet 4.6
    #[serde(rename = "claude-sonnet-4-6")]
    Sonnet46,
    /// Opus 4.6
    #[serde(rename = "claude-opus-4-6")]
    Opus46,
    /// Opus 4.7. 1M context, up to 128k output tokens. There is no separate
    /// id for the context size: Claude Code's `[1m]` suffix is its own
    /// notation.
    #[serde(rename = "claude-opus-4-7")]
    Opus47,
    /// Opus 4.8. 1M context, up to 128k output tokens. The first model to
    /// support
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    #[serde(rename = "claude-opus-4-8")]
    Opus48,

    // ── Claude 5.x ───────────────────────────────────────────────────────
    /// Sonnet 5. 1M context, up to 128k output tokens. Unlike the rest of
    /// the 5.x models it does *not* support
    /// [mid-conversation system messages](crate::prompt::message::Role::System):
    /// it ignores them, with no error.
    #[serde(rename = "claude-sonnet-5")]
    Sonnet5,
    /// Opus 5. 1M context, up to 128k output tokens. Supports
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    #[serde(rename = "claude-opus-5")]
    Opus5,
    /// Fable 5 — the first Mythos-class model (above Opus in capability).
    /// 1M context, up to 128k output tokens.
    #[serde(rename = "claude-fable-5")]
    Fable5,
    /// Mythos 5 — Fable 5 without the dual-use safety measures; available
    /// only to approved organizations (account-gated). 1M context, up to 128k
    /// output tokens.
    #[serde(rename = "claude-mythos-5")]
    Mythos5,
    /// Opus 5.5. 1M context, up to 128k output tokens. Supports
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    #[serde(rename = "claude-opus-5-5")]
    Opus55,
    /// Sonnet 5.5. 1M context, up to 128k output tokens. Supports
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    #[serde(rename = "claude-sonnet-5-5")]
    Sonnet55,
    /// Haiku 5.5. 1M context, up to 128k output tokens. Supports
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    /// This is the default model.
    #[default]
    #[serde(rename = "claude-haiku-5-5")]
    Haiku55,
    /// Fable 5.2. 1M context, up to 128k output tokens. Supports
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    #[serde(rename = "claude-fable-5-2")]
    Fable52,
    /// Mythos 5.2 — Fable 5.2 for organizations verified through
    /// Anthropic's verification programs (account-gated). 1M context, up to
    /// 128k output tokens.
    #[serde(rename = "claude-mythos-5-2")]
    Mythos52,
    /// Opus 5.6. 1M context, up to 128k output tokens. Supports
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    #[serde(rename = "claude-opus-5-6")]
    Opus56,
    /// Sonnet 5.6. 1M context, up to 128k output tokens. Supports
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    #[serde(rename = "claude-sonnet-5-6")]
    Sonnet56,
    /// Fable 5.1. 1M context, up to 128k output tokens. Supports
    /// [mid-conversation system messages](crate::prompt::message::Role::System).
    #[serde(rename = "claude-fable-5-1")]
    Fable51,
    /// Mythos 5.1 — Fable 5.1 for approved organizations (account-gated).
    /// 1M context, up to 128k output tokens.
    #[serde(rename = "claude-mythos-5-1")]
    Mythos51,
}

impl Id {
    /// The canonical wire id — the exact string the API expects and echoes
    /// back (e.g. `claude-opus-4-8`), matching this variant's `serde(rename)`.
    ///
    /// This is the single source of truth for a known model's string form;
    /// [`Model::name`] delegates here. There is deliberately no short "display"
    /// form on [`Id`] — a human-readable label is the API's concern and lives on
    /// [`ModelInfo::display_name`], which `/v1/models` returns.
    pub fn name(self) -> &'static str {
        match self {
            Id::Sonnet37 => "claude-3-7-sonnet-latest",
            Id::Sonnet37_20250219 => "claude-3-7-sonnet-20250219",
            Id::Sonnet35 => "claude-3-5-sonnet-latest",
            Id::Sonnet35_20240620 => "claude-3-5-sonnet-20240620",
            Id::Sonnet35_20241022 => "claude-3-5-sonnet-20241022",
            Id::Opus30 => "claude-3-opus-latest",
            Id::Opus30_20240229 => "claude-3-opus-20240229",
            Id::Haiku35 => "claude-3-5-haiku-latest",
            Id::Haiku35_20241022 => "claude-3-5-haiku-20241022",
            Id::Haiku30 => "claude-3-haiku-20240307",
            Id::Opus41_20250805 => "claude-opus-4-1-20250805",
            Id::Opus41 => "claude-opus-4-1",
            Id::Haiku45_20251001 => "claude-haiku-4-5-20251001",
            Id::Haiku45 => "claude-haiku-4-5",
            Id::Sonnet45_20250929 => "claude-sonnet-4-5-20250929",
            Id::Sonnet45 => "claude-sonnet-4-5",
            Id::Opus45_20251101 => "claude-opus-4-5-20251101",
            Id::Opus45 => "claude-opus-4-5",
            Id::Sonnet46 => "claude-sonnet-4-6",
            Id::Opus46 => "claude-opus-4-6",
            Id::Opus47 => "claude-opus-4-7",
            Id::Opus48 => "claude-opus-4-8",
            Id::Sonnet5 => "claude-sonnet-5",
            Id::Opus5 => "claude-opus-5",
            Id::Fable5 => "claude-fable-5",
            Id::Mythos5 => "claude-mythos-5",
            Id::Opus55 => "claude-opus-5-5",
            Id::Sonnet55 => "claude-sonnet-5-5",
            Id::Haiku55 => "claude-haiku-5-5",
            Id::Fable52 => "claude-fable-5-2",
            Id::Mythos52 => "claude-mythos-5-2",
            Id::Opus56 => "claude-opus-5-6",
            Id::Sonnet56 => "claude-sonnet-5-6",
            Id::Fable51 => "claude-fable-5-1",
            Id::Mythos51 => "claude-mythos-5-1",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "client")]
    use crate::Client;
    #[cfg(feature = "client")]
    use crate::{Prompt, prompt::message::Role};
    #[cfg(feature = "client")]
    use strum::IntoEnumIterator;

    #[cfg(feature = "client")]
    const CRATE_ROOT: &str = env!("CARGO_MANIFEST_DIR");

    #[cfg(feature = "client")]
    fn load_api_key() -> Option<String> {
        use std::fs::File;
        use std::io::Read;
        use std::path::Path;

        let mut file =
            File::open(Path::new(CRATE_ROOT).join("api.key")).ok()?;
        let mut key = String::new();
        file.read_to_string(&mut key).unwrap();
        Some(key.trim().to_string())
    }

    #[test]
    fn test_model_deserialize() {
        const JSON:&[u8] = b"{\"data\":[{\"type\":\"model\",\"id\":\"claude-3-5-sonnet-20241022\",\"display_name\":\"Claude 3.5 Sonnet (New)\",\"created_at\":\"2024-10-22T00:00:00Z\"},{\"type\":\"model\",\"id\":\"claude-3-5-haiku-20241022\",\"display_name\":\"Claude 3.5 Haiku\",\"created_at\":\"2024-10-22T00:00:00Z\"},{\"type\":\"model\",\"id\":\"claude-3-5-sonnet-20240620\",\"display_name\":\"Claude 3.5 Sonnet (Old)\",\"created_at\":\"2024-06-20T00:00:00Z\"},{\"type\":\"model\",\"id\":\"claude-3-haiku-20240307\",\"display_name\":\"Claude 3 Haiku\",\"created_at\":\"2024-03-07T00:00:00Z\"},{\"type\":\"model\",\"id\":\"claude-3-opus-20240229\",\"display_name\":\"Claude 3 Opus\",\"created_at\":\"2024-02-29T00:00:00Z\"},{\"type\":\"model\",\"id\":\"claude-3-sonnet-20240229\",\"display_name\":\"Claude 3 Sonnet\",\"created_at\":\"2024-02-29T00:00:00Z\"},{\"type\":\"model\",\"id\":\"claude-2.1\",\"display_name\":\"Claude 2.1\",\"created_at\":\"2023-11-21T00:00:00Z\"},{\"type\":\"model\",\"id\":\"claude-2.0\",\"display_name\":\"Claude 2.0\",\"created_at\":\"2023-07-11T00:00:00Z\"}],\"has_more\":false,\"first_id\":\"claude-3-5-sonnet-20241022\",\"last_id\":\"claude-2.0\"}";
        let models = serde_json::from_slice::<Models>(JSON).unwrap();
        assert_eq!(models.len(), 8);
    }

    /// #119: a `Models` can be built without deserializing — from an iterator,
    /// from a `Vec`, or mutated in place through `DerefMut` — so tests can mock
    /// the model list. `data` is public too.
    #[test]
    fn test_models_construct_for_mocking() {
        let offered = [
            info(Id::Opus48, 200_000, 64_000),
            info(Id::Haiku45, 200_000, 64_000),
        ];

        // FromIterator / .collect()
        let mut models: Models = offered.iter().cloned().collect();
        assert_eq!(models.len(), 2); // via Deref<Target = Vec<_>>
        assert_eq!(models[0].id, Id::Opus48);

        // DerefMut lets it be mutated in place.
        models.push(info(Id::Sonnet45, 200_000, 64_000));
        assert_eq!(models.len(), 3);
        models.pop();

        // From<Vec> and the public `data` field.
        let from_vec = Models::from(offered.to_vec());
        assert_eq!(from_vec.data.len(), 2);

        // IntoIterator by value.
        let ids: Vec<Model> = from_vec.into_iter().map(|m| m.id).collect();
        assert_eq!(ids, [Id::Opus48, Id::Haiku45]); // Model: PartialEq<Id>

        // Round-trips through the wire shape it deserializes from.
        let json = serde_json::to_string(&models).unwrap();
        assert_eq!(serde_json::from_str::<Models>(&json).unwrap().len(), 2);
    }

    #[test]
    fn test_model_capabilities_deserialize() {
        // A current-shape `/v1/models` entry, with the full `capabilities`
        // tree, token limits, and the `type` discriminator.
        const JSON: &str = r#"{
          "id": "claude-opus-4-6",
          "capabilities": {
            "batch": { "supported": true },
            "citations": { "supported": true },
            "code_execution": { "supported": true },
            "context_management": {
              "clear_thinking_20251015": { "supported": true },
              "clear_tool_uses_20250919": { "supported": true },
              "compact_20260112": { "supported": true },
              "supported": true
            },
            "effort": {
              "high": { "supported": true },
              "low": { "supported": true },
              "max": { "supported": true },
              "medium": { "supported": true },
              "supported": true,
              "xhigh": { "supported": true }
            },
            "image_input": { "supported": true },
            "pdf_input": { "supported": true },
            "structured_outputs": { "supported": true },
            "thinking": {
              "supported": true,
              "types": {
                "adaptive": { "supported": true },
                "enabled": { "supported": true }
              }
            }
          },
          "created_at": "2026-02-04T00:00:00Z",
          "display_name": "Claude Opus 4.6",
          "max_input_tokens": 200000,
          "max_tokens": 64000,
          "type": "model"
        }"#;

        let model: ModelInfo = serde_json::from_str(JSON).unwrap();
        assert_eq!(model.id, Id::Opus46);
        assert_eq!(model.display_name, "Claude Opus 4.6");
        assert_eq!(model.max_input_tokens, 200000);
        assert_eq!(model.max_tokens, 64000);
        assert_eq!(model.kind, Kind::Model);

        let caps = &model.capabilities;
        assert!(caps.batch.supported);
        assert!(caps.citations.supported);
        assert!(caps.code_execution.supported);
        assert!(caps.image_input.supported);
        assert!(caps.pdf_input.supported);
        assert!(caps.structured_outputs.supported);

        // Sugar: a `Capability` compares straight against `bool`, both ways.
        assert!(caps.pdf_input == true);
        assert!(true == caps.image_input);

        // Open-ended strategy / level maps land in their sub-maps, with
        // `supported` pulled out of the flattened object.
        assert!(caps.context_management.supported);
        assert!(
            caps.context_management.strategies["compact_20260112"].supported
        );
        assert!(!caps.context_management.strategies.contains_key("supported"));

        // Effort levels are keyed by the typed `Effort`; a known level is a
        // unit variant, and `supported` does not leak into the map.
        assert!(caps.effort.supported);
        assert!(caps.effort.levels[&Effort::XHigh].supported);
        assert_eq!(caps.effort.levels.len(), 5);
        assert!(!caps.effort.levels.contains_key(&Effort::from("supported")));

        assert!(caps.thinking.supported);
        assert!(caps.thinking.types["adaptive"].supported);

        // Round-trips: re-serializing and parsing yields the same value.
        let json = serde_json::to_string(&model).unwrap();
        let round: ModelInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(round.capabilities, model.capabilities);
        assert_eq!(round.kind, Kind::Model);
    }

    /// Live (2026-12-23): `GET /v1/models` as it is, every field kept, and
    /// every id one this crate knows.
    #[test]
    fn captured_models_round_trip() {
        let models: Models = crate::utils::roundtrip(include_str!(
            "../test/data/models/list.response.json"
        ));
        assert!(!models.has_more && models.next().is_none());
        assert_eq!(models.first_id.as_deref(), Some(models[0].id.name()));
        for info in &models {
            assert!(matches!(info.id, Model::Anthropic(_)), "{}", info.id);
            assert!(!matches!(info.line, None | Some(Line::Other(_))));
            assert!(!matches!(info.lifecycle, Lifecycle::Other(_)));
        }

        let find = |id: Id| models.iter().find(|m| m.id == id).unwrap();
        // The one deprecated model of the day.
        let opus45 = find(Id::Opus45_20251101);
        assert_eq!(opus45.lifecycle, Lifecycle::Deprecated);
        assert!(opus45.deprecated_at < opus45.retires_at);
        // Haiku 4.5 runs the code execution tool, but code there can't call
        // other tools: the two capabilities the release notes tell apart.
        let haiku45 = &find(Id::Haiku45_20251001).capabilities;
        assert!(haiku45.server_tools.tools["code_execution"].supported);
        assert!(!haiku45.code_execution.supported);
        assert!(!haiku45.async_tools.supported);
        let sonnet55 = &find(Id::Sonnet55).capabilities;
        assert!(sonnet55.async_tools.supported);
        assert!(sonnet55.thinking.types["between_tools"].supported);
        assert!(!sonnet55.thinking.types["disabled"].supported);
    }

    /// Live (2026-12-23), with the flags `compact-2026-09-04` and
    /// `server-side-fallback-2026-07-01`: each adds its field.
    #[test]
    fn captured_beta_models_round_trip() {
        let models: Models = crate::utils::roundtrip(include_str!(
            "../test/data/models/list_beta.response.json"
        ));
        let sonnet = &models[0];
        assert_eq!(
            sonnet.allowed_fallback_models.as_deref().unwrap(),
            [Id::Sonnet5, Id::Sonnet55]
        );
        let compaction = sonnet.capabilities.compaction.as_ref().unwrap();
        assert!(compaction.supported);
        assert!(compaction.types["summarize"].supported);
    }

    #[test]
    fn unstated_compaction_meets_only_a_request_without_it() {
        let unstated = Capabilities::default();
        let wants = Capabilities {
            compaction: Some(CompactionSupport {
                supported: true,
                types: [("summarize".into(), true.into())].into(),
            }),
            ..Default::default()
        };
        assert!(!unstated.satisfies(&wants));
        assert!(wants.satisfies(&wants) && wants.satisfies(&unstated));
        let unsupported = Capabilities {
            compaction: Some(CompactionSupport::default()),
            ..Default::default()
        };
        assert!(unstated.satisfies(&unsupported));
    }

    #[cfg(feature = "client")]
    #[test]
    fn a_query_is_a_query_string() {
        let ask = |query: Query| {
            let mut url = reqwest::Url::parse("https://x.example/m").unwrap();
            query.append_to(&mut url);
            url.query().map(str::to_owned)
        };
        assert_eq!(ask(Query::default()), None);
        assert_eq!(
            ask(page::Query::default().limit(5).into()),
            Some("limit=5".into())
        );
        // Escaped brackets, as captured.
        assert_eq!(
            ask(Query::default()
                .lifecycle(Lifecycle::Retired)
                .lifecycle(Lifecycle::Active)
                .limit(2)),
            Some(
                "limit=2&lifecycle%5B%5D=retired&lifecycle%5B%5D=active".into()
            )
        );
    }

    /// Live (2026-12-23): `GET /v1/models/claude-haiku-4-5`, an alias,
    /// answers with the dated id.
    #[test]
    fn captured_model_round_trips() {
        let info: ModelInfo = crate::utils::roundtrip(include_str!(
            "../test/data/models/retrieve.response.json"
        ));
        assert_eq!(info.id, Id::Haiku45_20251001);
        assert_eq!(info.line, Some(Line::Haiku));
    }

    /// Documented as nullable, though no captured model has one: a `null`
    /// reads as unstated or unsupported, and doesn't fail the list.
    #[test]
    fn nulls_read_as_unstated() {
        let info: ModelInfo = serde_json::from_value(serde_json::json!({
            "type": "model",
            "id": "claude-future",
            "display_name": "Claude Future",
            "created_at": "2030-01-01T00:00:00Z",
            "line": null,
            "capabilities": null,
            "max_input_tokens": null,
            "max_tokens": null,
        }))
        .unwrap();
        assert_eq!(info.capabilities, Capabilities::default());
        assert_eq!((info.max_input_tokens, info.max_tokens), (0, 0));

        let caps: Capabilities = serde_json::from_value(serde_json::json!({
            "effort": { "supported": true, "xhigh": null },
        }))
        .unwrap();
        assert!(!caps.effort.levels[&Effort::XHigh].supported);
    }

    /// A line or stage added later round-trips instead of failing the list.
    #[test]
    fn unknown_lines_and_stages_round_trip() {
        let saga: Line = crate::utils::roundtrip(r#""saga""#);
        assert_eq!(saga, Line::Other("saga".into()));
        assert_eq!(saga.to_string(), "saga");
        let opus: Line = crate::utils::roundtrip(r#""opus""#);
        assert_eq!(opus, Line::Opus);
        let stage: Lifecycle = crate::utils::roundtrip(r#""preview""#);
        assert_eq!(stage, Lifecycle::Other("preview".into()));
        for stage in [
            Lifecycle::Active,
            Lifecycle::Deprecated,
            Lifecycle::Retired,
            stage,
        ] {
            assert_eq!(serde_json::to_value(&stage).unwrap(), stage.name());
        }
        for line in [
            Line::Haiku,
            Line::Sonnet,
            Line::Opus,
            Line::Fable,
            Line::Mythos,
        ] {
            assert_eq!(serde_json::to_value(&line).unwrap(), line.name());
        }
    }

    #[test]
    fn test_model_capabilities_default_when_absent() {
        // An older-shape entry with no `capabilities` / token limits still
        // parses, defaulting to "unsupported" / zero.
        const JSON: &str = r#"{
          "type": "model",
          "id": "claude-3-5-haiku-20241022",
          "display_name": "Claude 3.5 Haiku",
          "created_at": "2024-10-22T00:00:00Z"
        }"#;

        let model: ModelInfo = serde_json::from_str(JSON).unwrap();
        assert_eq!(model.capabilities, Capabilities::default());
        assert_eq!(model.max_tokens, 0);
        assert!(!model.capabilities.thinking.supported);
        assert!(model.capabilities.thinking.types.is_empty());
    }

    /// A minimal [`ModelInfo`] for negotiation tests: given `id`, default caps,
    /// and the given token ceilings.
    fn info(id: Id, max_input_tokens: u32, max_tokens: u32) -> ModelInfo {
        ModelInfo::new(id, "test")
            .max_input_tokens(max_input_tokens)
            .max_tokens(max_tokens)
    }

    #[test]
    fn test_capability_satisfies() {
        let yes = Capability::from(true);
        let no = Capability::from(false);

        // requested ⟹ offered: only "asked but not offered" fails.
        assert!(yes.satisfies(&yes));
        assert!(yes.satisfies(&no)); // offered extra, ignored
        assert!(no.satisfies(&no)); // didn't ask
        assert!(!no.satisfies(&yes)); // asked, not offered
    }

    #[test]
    fn test_capabilities_satisfies_flat() {
        let mut offered = Capabilities::default();
        let mut requested = Capabilities::default();

        // Empty request is met by anything, including an empty offer.
        assert!(offered.satisfies(&requested));

        // Ask for pdf the offer lacks -> rejected; grant it -> satisfied.
        requested.pdf_input = true.into();
        assert!(!offered.satisfies(&requested));
        offered.pdf_input = true.into();
        assert!(offered.satisfies(&requested));

        // An unrequested capability the offer happens to provide is ignored.
        offered.citations = true.into();
        assert!(offered.satisfies(&requested));
    }

    #[test]
    fn test_capabilities_satisfies_nested_maps() {
        let mut offered = Capabilities::default();
        let mut requested = Capabilities::default();

        // Request a thinking type and the top-level flag.
        requested.thinking.supported = true;
        requested
            .thinking
            .types
            .insert("adaptive".into(), true.into());

        // Offer the flag but not the type -> rejected.
        offered.thinking.supported = true;
        assert!(!offered.satisfies(&requested));

        // Offer the type as well -> satisfied.
        offered
            .thinking
            .types
            .insert("adaptive".into(), true.into());
        assert!(offered.satisfies(&requested));

        // A strategy present but explicitly unsupported does not satisfy.
        requested
            .context_management
            .strategies
            .insert("compact_20260112".into(), true.into());
        offered
            .context_management
            .strategies
            .insert("compact_20260112".into(), false.into());
        assert!(!offered.satisfies(&requested));
        offered
            .context_management
            .strategies
            .insert("compact_20260112".into(), true.into());
        assert!(offered.satisfies(&requested));

        // So with a server tool.
        requested
            .server_tools
            .tools
            .insert("web_search".into(), true.into());
        assert!(!offered.satisfies(&requested));
        offered
            .server_tools
            .tools
            .insert("web_search".into(), true.into());
        assert!(offered.satisfies(&requested));

        // Effort levels are keyed by the typed `Effort`.
        requested.effort.levels.insert(Effort::High, true.into());
        assert!(!offered.satisfies(&requested));
        offered.effort.levels.insert(Effort::High, true.into());
        assert!(offered.satisfies(&requested));
    }

    #[test]
    fn test_model_info_satisfies_id_and_tokens() {
        let offered = info(Id::Opus48, 200_000, 64_000);

        // Identical -> satisfies.
        assert!(offered.satisfies(&info(Id::Opus48, 200_000, 64_000)));

        // Different id -> never.
        assert!(!offered.satisfies(&info(Id::Haiku45, 200_000, 64_000)));

        // requested ceilings <= offered pass; exceeding either fails.
        assert!(offered.satisfies(&info(Id::Opus48, 100_000, 32_000)));
        assert!(offered.satisfies(&info(Id::Opus48, 0, 0))); // no requirement
        assert!(!offered.satisfies(&info(Id::Opus48, 200_001, 64_000)));
        assert!(!offered.satisfies(&info(Id::Opus48, 200_000, 64_001)));

        // An offer with unknown (0) ceilings meets only a 0 request.
        let unknown = info(Id::Opus48, 0, 0);
        assert!(unknown.satisfies(&info(Id::Opus48, 0, 0)));
        assert!(!unknown.satisfies(&info(Id::Opus48, 1, 0)));
        assert!(!unknown.satisfies(&info(Id::Opus48, 0, 1)));
    }

    #[test]
    fn test_model_info_satisfies_capabilities() {
        let mut offered = info(Id::Opus48, 200_000, 64_000);
        let mut requested = info(Id::Opus48, 200_000, 64_000);

        requested.capabilities.batch = true.into();
        assert!(!offered.satisfies(&requested));
        offered.capabilities.batch = true.into();
        assert!(offered.satisfies(&requested));
    }

    #[test]
    fn test_id_name() {
        // `Id::name` is the canonical wire id — identical to `Model::name` and
        // to the variant's `serde(rename)`. There is no short display form.
        assert_eq!(Id::Sonnet35.name(), "claude-3-5-sonnet-latest");
        assert_eq!(Id::Opus30_20240229.name(), "claude-3-opus-20240229");
        assert_eq!(Id::Haiku30.name(), "claude-3-haiku-20240307");
        assert_eq!(Id::Opus48.name(), "claude-opus-4-8");
        assert_eq!(Id::Sonnet5.name(), "claude-sonnet-5");
        assert_eq!(Id::Opus5.name(), "claude-opus-5");
        assert_eq!(Id::Fable5.name(), "claude-fable-5");
        assert_eq!(Id::Fable52.name(), "claude-fable-5-2");
        assert_eq!(Id::Opus56.name(), "claude-opus-5-6");
        assert_eq!(Id::Sonnet56.name(), "claude-sonnet-5-6");
        assert_eq!(Id::Fable51.name(), "claude-fable-5-1");
        assert_eq!(Id::Mythos51.name(), "claude-mythos-5-1");
        assert_eq!(Id::Haiku55.name(), "claude-haiku-5-5");

        // `Model::name` delegates to `Id::name` for known models.
        assert_eq!(Model::Anthropic(Id::Opus48).name(), Id::Opus48.name());

        let model: Model = "custom_model".into();
        assert_eq!(model.name(), "custom_model");
        assert_eq!(model, "custom_model");
    }

    /// Regression for #109: `Model`'s hand-written `PartialEq` impls compare
    /// against the **wire id**, not a short display form. Before the fix they
    /// reached for `Id::name`'s display string and these were all `false`.
    #[test]
    fn test_model_eq_uses_wire_id() {
        use strum::IntoEnumIterator;
        // Every known id equals its own wire string, in both directions, and
        // serde round-trips a bare wire string to the same `Anthropic` variant.
        for id in Id::iter() {
            let wire = id.name();
            let anthropic = Model::Anthropic(id);

            // PartialEq<S: AsRef<str>> for Model
            assert_eq!(anthropic, wire, "Anthropic({id:?}) == {wire:?}");
            // PartialEq<Id> for Model, exercised via an Other carrying the wire
            // id — `Model::from` would normalize it, so build Other directly.
            assert_eq!(
                Model::Other(wire.into()),
                id,
                "Other({wire:?}) == {id:?}"
            );
            // The wire string parses back to the known variant (not Other).
            assert_eq!(Model::from(wire), anthropic, "from({wire:?})");
        }
    }

    /// Any string at all is a model's name, and is kept as it is.
    #[test]
    fn a_name_json_would_escape_is_kept() {
        for name in ["", "a\"b", r"a\b", r"a\n", "a\nb\0", "llama3:8b"] {
            assert_eq!(Model::from(name), Model::Other(name.into()));
        }
    }

    // Some of these overlap, but it's fine.

    #[test]
    fn test_id_from_str() {
        let model: Model = "custom_model".into();
        assert_eq!(model, "custom_model");
    }

    #[test]
    fn test_id_conversion_from_anthropic_model() {
        let model: Model = Id::Sonnet35.into();
        assert_eq!(model, Id::Sonnet35);
    }

    #[test]
    fn test_id_conversion_from_str() {
        // custom model
        let model: Model = "custom_model".into();
        assert_eq!(model, "custom_model");

        // known model
        let model: Model = "claude-3-5-sonnet-latest".into();
        assert_eq!(model, Id::Sonnet35);

        // Claude 4
        let model: Model = "claude-opus-4-6".into();
        assert_eq!(model, Id::Opus46);
        let model: Model = "claude-haiku-4-5".into();
        assert_eq!(model, Id::Haiku45);
    }

    #[test]
    fn test_default_model() {
        assert_eq!(Id::default(), Id::Haiku55);
        assert_eq!(Model::default(), Id::Haiku55);
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn test_ids_are_valid() {
        // Not probed live: RETIRED ids 404 for everyone *on the API* (the
        // whole Claude 3 family, verified 2026-06-11 — retirement differs
        // by surface: claude.ai un-retired Opus 3 by popular demand); Opus
        // 4.1 retired 2026-08 and Sonnet 4.5 2026-11-30 (also
        // `#[deprecated]` on the `Id` variants —
        // still reachable on third-party hosts under the same wire id, so
        // it stays in the enum rather than being deleted). GATED ids exist
        // but 404 on accounts without the entitlement (Mythos is
        // org-approved). A *typo'd* new variant still fails: it's in
        // neither list. When a model retires, move it here — consciously.
        const RETIRED: &[Id] = &[
            Id::Haiku30,
            Id::Haiku35,
            Id::Haiku35_20241022,
            Id::Opus30,
            Id::Opus30_20240229,
            Id::Opus41,
            Id::Opus41_20250805,
            Id::Sonnet45,
            Id::Sonnet45_20250929,
            Id::Sonnet35,
            Id::Sonnet35_20240620,
            Id::Sonnet35_20241022,
            Id::Sonnet37,
            Id::Sonnet37_20250219,
        ];
        const GATED: &[Id] = &[Id::Mythos5, Id::Mythos51, Id::Mythos52];

        let key = load_api_key().expect("API key not found");
        let client = Client::new(key).unwrap();

        let mut prompt = Prompt::default()
            .add_message((Role::User, "Emit just the \"🙏\" emoji, please."))
            .unwrap();

        for model in Id::iter() {
            if RETIRED.contains(&model) || GATED.contains(&model) {
                continue;
            }
            prompt.model = model.into();

            // If this fails (because a new model was added), it should be:
            // * added to the list of models above and
            // * the `latest` aliases should be updated
            // * the `name` method updated
            //
            // 15 sequential live calls — concurrently with the rest of the
            // `--ignored` suite — *will* see transient 429/529s, so retry
            // those rather than flake, backing off on `retry_after()` (see
            // `crate::utils::retry_transient`). A non-retryable error (e.g. a
            // genuine 404 for a typo'd/retired id) still surfaces here.
            let response =
                crate::utils::retry_transient(&format!("{model:?}"), || {
                    client.message(&prompt)
                })
                .await
                .unwrap_or_else(|e| panic!("{model:?}: {e}"));

            // Only date-pinned ids echo back verbatim; aliases (3.x
            // `-latest`, 4.x+ undated like `claude-opus-4-0`) resolve
            // server-side to whatever dated id is current.
            let pinned = Model::from(model)
                .name()
                .rsplit('-')
                .next()
                .is_some_and(|tail| {
                    tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit())
                });
            if pinned {
                assert_eq!(response.model, model);
            }
        }
    }
}
