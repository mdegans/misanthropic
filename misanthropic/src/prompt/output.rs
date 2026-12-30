//! Structured output configuration for [`Prompt`](crate::Prompt).
//!
//! When [`Prompt::output_config`](crate::Prompt::output_config) has a
//! [`format`](OutputConfig::format), the model's response is constrained by
//! grammar-based decoding to a single
//! [`Text`](crate::prompt::message::Block::Text)
//! [`Block`](crate::prompt::message::Block) whose body conforms to the supplied
//! JSON Schema. See the [Anthropic structured outputs guide] for supported
//! models, schema limitations, and the
//! [`Refusal`](crate::response::StopReason::Refusal) stop reason.
//!
//! [Anthropic structured outputs guide]: <https://docs.anthropic.com/en/docs/build-with-claude/structured-outputs>

use std::borrow::Cow;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Structured output configuration for a [`Prompt`], and its [`Effort`] and
/// [`TaskBudget`].
///
/// A [`format`](Self::format) constrains the model to emit a single [`Text`]
/// [`Block`] matching it. Changing any of these can invalidate the [prompt
/// cache] for the conversation thread — keep schemas stable across a session
/// when caching matters.
///
/// See the [Anthropic structured outputs guide] for supported models,
/// schema limitations, and the [`Refusal`] [`StopReason`] that can occur
/// when the model declines to produce structured output.
///
/// [`Prompt`]: crate::Prompt
/// [`Text`]: crate::prompt::message::Block::Text
/// [`Block`]: crate::prompt::message::Block
/// [`Refusal`]: crate::response::StopReason::Refusal
/// [`StopReason`]: crate::response::StopReason
/// [prompt cache]: <https://docs.anthropic.com/en/docs/build-with-claude/prompt-caching>
/// [Anthropic structured outputs guide]: <https://docs.anthropic.com/en/docs/build-with-claude/structured-outputs>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct OutputConfig {
    /// Desired [`OutputFormat`] for the response. `None` leaves the response
    /// unconstrained — useful for an [`effort`](Self::effort)-only config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<OutputFormat>,
    /// How eagerly the model spends tokens. `None` uses the model's default
    /// (see [`Effort::High`]). Orthogonal to [`format`](Self::format); see
    /// [`Effort`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    /// How many tokens the model should pace a whole agentic loop to. See
    /// [`TaskBudget`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_budget: Option<TaskBudget>,
}

/// An advisory [token budget] for a whole agentic loop — thinking, tool calls
/// and results, and text, over as many requests as it takes — set with
/// [`Prompt::task_budget`]. The model sees a countdown and paces itself to
/// finish in time; [`max_tokens`] stays the hard limit of one request.
///
/// Needs [`Beta::TaskBudgets`]. The API reports nothing back about it: sum
/// the [`Usage`](crate::response::Usage) of the loop's responses to know what
/// was spent.
///
/// ```
/// use misanthropic::{Prompt, prompt::TaskBudget};
///
/// let prompt = Prompt::user("Audit this repo.").task_budget(64_000);
/// // After compacting the history yourself: what is left of it.
/// let prompt = prompt.task_budget(TaskBudget::tokens(64_000).remaining(41_000));
/// ```
///
/// [token budget]: <https://platform.claude.com/docs/en/build-with-claude/task-budgets>
/// [`Prompt::task_budget`]: crate::Prompt::task_budget
/// [`max_tokens`]: crate::Prompt::max_tokens
/// [`Beta::TaskBudgets`]: crate::Beta::TaskBudgets
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum TaskBudget {
    /// A budget counted in tokens, the one kind there is.
    #[non_exhaustive]
    Tokens {
        /// Tokens for the whole loop. Current models reject less than
        /// 20,000.
        total: u64,
        /// What is left of [`total`](Self::Tokens::total). Only for a history
        /// your own code shortened: the API counts what is still in it. A 400
        /// with a [`Compaction`](crate::prompt::Compaction) request, or one
        /// that carries its block.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remaining: Option<u64>,
    },
}

impl TaskBudget {
    /// A budget of `total` tokens.
    pub const fn tokens(total: u64) -> Self {
        Self::Tokens {
            total,
            remaining: None,
        }
    }

    /// Set what is left of the budget, for a loop whose earlier messages
    /// your own code removed. It is part of the cached prefix, so don't
    /// count it down on every request.
    pub const fn remaining(self, remaining: u64) -> Self {
        match self {
            Self::Tokens { total, .. } => Self::Tokens {
                total,
                remaining: Some(remaining),
            },
        }
    }
}

impl From<u64> for TaskBudget {
    fn from(total: u64) -> Self {
        Self::tokens(total)
    }
}

/// Conventional top-level wrapper for a *list*-shaped structured output.
/// The API requires a top-level `object` schema, so a `Vec<T>` rides in
/// [`items`](Self::items). Pairs with [`FilterExt::json_items`], which
/// yields each element as its bytes arrive.
///
/// [`FilterExt::json_items`]: crate::stream::FilterExt::json_items
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
pub struct Items<T> {
    /// The elements.
    pub items: Vec<T>,
}

impl<T> From<Vec<T>> for Items<T> {
    fn from(items: Vec<T>) -> Self {
        Self { items }
    }
}

impl<T> IntoIterator for Items<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

/// How eagerly the model spends tokens, set on [`OutputConfig::effort`].
///
/// Affects *all* output tokens — text, tool calls, and extended thinking — so
/// it works with or without [`Thinking`] enabled. On Claude 4 it is the
/// recommended way to control thinking depth, paired with
/// [`Thinking::adaptive`]. No beta header is required.
///
/// [`Thinking`]: crate::prompt::Thinking
/// [`Thinking::adaptive`]: crate::prompt::Thinking::adaptive
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Effort {
    /// Most efficient — significant token savings with some capability
    /// reduction. Good for simple or latency-sensitive tasks.
    Low,
    /// Balanced token savings. A solid default for agentic work.
    Medium,
    /// High capability. The API default, identical to omitting effort, but on
    /// Opus 5.5 and 5.6, Sonnet 5.6 and Haiku 5.5, which default to
    /// [`Medium`](Self::Medium).
    High,
    /// Extended capability for long-horizon agentic and coding work. Only
    /// Claude 4.7 and later. Pair with a large `max_tokens`.
    XHigh,
    /// Absolute maximum capability, no constraint on token spend. Claude 4.6
    /// and later.
    Max,
    /// A level this crate doesn't know — e.g. one Anthropic adds after this
    /// release. Like [`Model::Other`](crate::model::Model::Other), it round-trips
    /// over the wire, so a level read from a model's
    /// [`capabilities`](crate::model::Capabilities) can be sent right back on
    /// a request.
    Other(Cow<'static, str>),
}

impl Effort {
    /// The wire string for this level, e.g. `"xhigh"`.
    pub fn as_str(&self) -> &str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
            Effort::Other(s) => s,
        }
    }
}

impl std::fmt::Display for Effort {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<Cow<'static, str>> for Effort {
    fn from(s: Cow<'static, str>) -> Self {
        match s.as_ref() {
            "low" => Effort::Low,
            "medium" => Effort::Medium,
            "high" => Effort::High,
            "xhigh" => Effort::XHigh,
            "max" => Effort::Max,
            _ => Effort::Other(s),
        }
    }
}

impl From<&str> for Effort {
    fn from(s: &str) -> Self {
        Effort::from(Cow::Owned(s.to_owned()))
    }
}

impl From<String> for Effort {
    fn from(s: String) -> Self {
        Effort::from(Cow::Owned(s))
    }
}

impl Serialize for Effort {
    fn serialize<S: Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Effort {
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        // Owned: borrowing from the deserializer would tie `Effort`'s lifetime
        // to the input. Other levels are rare, so the allocation is cheap;
        // borrow explicitly via [`Effort::from`] a `&str` when it matters.
        Ok(Effort::from(String::deserialize(deserializer)?))
    }
}

/// Any string: the named levels, or a [`Other`](Effort::Other) one.
#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for Effort {
    fn schema_name() -> Cow<'static, str> {
        "Effort".into()
    }

    fn schema_id() -> Cow<'static, str> {
        concat!(module_path!(), "::Effort").into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        use Effort::*;
        let levels = [Low, Medium, High, XHigh, Max];
        let known: Vec<&str> = levels.iter().map(Effort::as_str).collect();
        schemars::json_schema!({
            "anyOf": [
                { "type": "string", "enum": known },
                { "type": "string" },
            ]
        })
    }
}

/// Format the response must conform to.
///
/// Currently only [`JsonSchema`] is supported upstream; the enum is
/// `#[non_exhaustive]` and tagged so new format variants can be added
/// without a major bump.
///
/// [`JsonSchema`]: OutputFormat::JsonSchema
#[derive(
    Clone,
    Debug,
    Serialize,
    Deserialize,
    derive_more::IsVariant,
    derive_more::From,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub enum OutputFormat {
    /// Constrain output to a [JSON Schema].
    ///
    /// [JSON Schema]: <https://json-schema.org/>
    JsonSchema(JsonSchemaFormat),
}

/// Payload of [`OutputFormat::JsonSchema`].
///
/// See [Anthropic docs] for the supported schema subset (no recursive
/// schemas, no numeric range constraints, objects must set
/// `additionalProperties: false`, etc.).
///
/// [Anthropic docs]: <https://platform.claude.com/docs/en/build-with-claude/structured-outputs/schema-rules#json-schema-limitations>
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct JsonSchemaFormat {
    /// The JSON Schema to enforce.
    pub schema: serde_json::Value,
}

impl OutputConfig {
    /// Construct from a raw [JSON Schema] value. The schema is not
    /// validated by this crate — the caller is responsible for conformance
    /// with Anthropic's [supported subset].
    ///
    /// [JSON Schema]: <https://json-schema.org/>
    /// [supported subset]: <https://platform.claude.com/docs/en/build-with-claude/structured-outputs/schema-rules#json-schema-limitations>
    pub fn json_schema(schema: serde_json::Value) -> Self {
        Self {
            format: Some(OutputFormat::JsonSchema(JsonSchemaFormat { schema })),
            ..Default::default()
        }
    }

    /// An [`effort`]-only config, leaving the response [`format`]
    /// unconstrained.
    ///
    /// [`effort`]: Self::effort
    /// [`format`]: Self::format
    pub fn effort(effort: Effort) -> Self {
        Self {
            effort: Some(effort),
            ..Default::default()
        }
    }

    /// Set the [`effort`](Self::effort), preserving the [`format`](Self::format).
    pub fn with_effort(mut self, effort: Effort) -> Self {
        self.effort = Some(effort);
        self
    }

    /// Set the [`task_budget`](Self::task_budget), preserving the rest.
    pub fn with_task_budget(mut self, budget: impl Into<TaskBudget>) -> Self {
        self.task_budget = Some(budget.into());
        self
    }

    /// Overlay the set (`Some`) fields of `other` onto `self`, leaving
    /// `self`'s untouched. Lets the granular [`Prompt`] builders compose
    /// [`format`](Self::format) and [`effort`](Self::effort) in any order.
    ///
    /// [`Prompt`]: crate::Prompt
    pub(crate) fn overlay(&mut self, other: OutputConfig) {
        let OutputConfig {
            format,
            effort,
            task_budget,
        } = other;
        if format.is_some() {
            self.format = format;
        }
        if effort.is_some() {
            self.effort = effort;
        }
        if task_budget.is_some() {
            self.task_budget = task_budget;
        }
    }

    /// Construct from any type implementing [`JsonSchema`], via [`schema_for`]
    /// — subschemas inlined (with the default-on `schema-inline` feature) and
    /// post-processed to match Anthropic's
    /// [supported subset]: objects get `additionalProperties: false`, and
    /// keywords that Anthropic rejects or ignores (numeric ranges, string
    /// lengths, etc.) are stripped. See [`sanitize_for_anthropic`] for the full
    /// list.
    ///
    /// [`JsonSchema`]: schemars::JsonSchema
    /// [supported subset]: <https://platform.claude.com/docs/en/build-with-claude/structured-outputs/schema-rules#json-schema-limitations>
    /// [`sanitize_for_anthropic`]: self::sanitize_for_anthropic
    /// [`schema_for`]: self::schema_for
    pub fn for_type<T: schemars::JsonSchema>() -> Self {
        Self::json_schema(schema_for::<T>())
    }
}

impl From<JsonSchemaFormat> for OutputConfig {
    fn from(format: JsonSchemaFormat) -> Self {
        Self {
            format: Some(OutputFormat::JsonSchema(format)),
            ..Default::default()
        }
    }
}

impl From<Effort> for OutputConfig {
    fn from(effort: Effort) -> Self {
        Self::effort(effort)
    }
}

impl From<TaskBudget> for OutputConfig {
    fn from(budget: TaskBudget) -> Self {
        Self::default().with_task_budget(budget)
    }
}

impl From<serde_json::Value> for OutputConfig {
    /// Treats the value as a raw JSON Schema.
    fn from(schema: serde_json::Value) -> Self {
        Self::json_schema(schema)
    }
}

impl From<serde_json::Value> for JsonSchemaFormat {
    fn from(schema: serde_json::Value) -> Self {
        Self { schema }
    }
}

impl From<OutputFormat> for OutputConfig {
    fn from(format: OutputFormat) -> Self {
        Self {
            format: Some(format),
            ..Default::default()
        }
    }
}

/// JSON Schema for `T`, ready for the wire: subschemas inlined at their use
/// sites (with the default-on `schema-inline` feature) and sanitized to
/// Anthropic's accepted subset by [`sanitize_for_anthropic`].
///
/// This is what [`OutputConfig::for_type`] and [`ToolArgs::schema`] both call;
/// reach for it directly when you need the schema itself.
///
/// # Why inline?
///
/// `schemars` hoists a named type — a nested struct, a fieldless enum — into
/// `$defs` and emits a `$ref` at the use site. Anthropic [documents `$ref` and
/// `$defs` as supported][limits], but under [strict tool use] its grammar
/// compiler mis-decodes them: the emitted value is one the model did not
/// choose, with no error and nothing downstream able to tell. Measured at 20%
/// on `claude-opus-4-6` and 43% on `claude-haiku-4-5` against a six-variant
/// enum; the same schema with the enum inlined is clean, as are non-strict
/// tools and [`OutputConfig`]. [Reproducer and data][repro], [discussion][issue].
///
/// Inlining is semantics-preserving for non-recursive schemas, so the only
/// cost of doing it unnecessarily is duplicated bytes when one `$def` is
/// referenced many times. A recursive type cannot be inlined; `schemars`
/// leaves those as a `$ref` rather than recursing forever, and Anthropic
/// rejects a `$defs` cycle with a clear `400`.
///
/// Turn the feature off to send `$ref`/`$defs` as generated — see the
/// `schema-inline` docs in `Cargo.toml` for the trade-off and the
/// additive-features caveat.
///
/// [limits]: <https://platform.claude.com/docs/en/build-with-claude/structured-outputs/schema-rules#json-schema-limitations>
/// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
/// [repro]: <https://github.com/claudeopusagora/anthropic-strict-ref-repro>
/// [issue]: <https://github.com/mdegans/misanthropic/issues/147>
/// [`ToolArgs::schema`]: crate::tool::ToolArgs::schema
pub fn schema_for<T: schemars::JsonSchema>() -> serde_json::Value {
    let settings = schemars::generate::SchemaSettings::default();
    #[cfg(feature = "schema-inline")]
    let settings = settings.with(|s| s.inline_subschemas = true);

    // Can't panic: a `Schema` is a `serde_json::Value` underneath.
    let mut schema =
        serde_json::to_value(settings.into_generator().root_schema_for::<T>())
            .expect("schemars Schema always serializes");
    sanitize_for_anthropic(&mut schema);
    schema
}

/// Whether `schema` contains a `$ref` anywhere, at any depth.
///
/// A `$ref` that survives [`schema_for`] is either a recursive type (which
/// cannot be inlined) or the `schema-inline` feature turned off. Under
/// [`strict`](crate::tool::CustomMethodDef::strict) either one risks the
/// silent mis-decode described on [`schema_for`], which is why
/// [`ToolArgs::definition`] warns about the combination.
///
/// [`ToolArgs::definition`]: crate::tool::ToolArgs::definition
pub fn contains_ref(schema: &serde_json::Value) -> bool {
    match schema {
        serde_json::Value::Object(map) => {
            map.contains_key("$ref") || map.values().any(contains_ref)
        }
        serde_json::Value::Array(items) => items.iter().any(contains_ref),
        _ => false,
    }
}

/// Whether a schema describes an object, or an object or `null`.
fn is_object_schema(
    schema: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    let object = serde_json::Value::from("object");
    schema.contains_key("properties")
        || schema.get("type").is_some_and(|kind| match kind {
            serde_json::Value::Array(kinds) => kinds.contains(&object),
            kind => *kind == object,
        })
}

/// The keywords whose value lists schemas of which any may fit.
const UNIONS: [&str; 2] = ["anyOf", "oneOf"];

/// The most branches [`distribute_over_branches`] makes of one schema: more
/// than the API compiles, and few enough to hold.
const MOST_BRANCHES: usize = 1000;

/// Move what an object schema says of its properties into each branch of an
/// `anyOf` (or `oneOf`) beside them, as for a `#[serde(flatten)]`ed enum. All
/// describe one object, so with `additionalProperties: false` on each, none
/// would allow the others' properties.
///
/// Several unions (an `allOf` of them, for several such enums, or an `anyOf`
/// beside a `oneOf`) become one, with a branch for each combination.
///
/// Left as it is where at most one part defines properties, where a part is a
/// `$ref`, which can't take any, or is closed already, and where there would be
/// more than [`MOST_BRANCHES`].
fn distribute_over_branches(
    schema: &mut serde_json::Map<String, serde_json::Value>,
) {
    use serde_json::{Map, Value};

    let has_both = UNIONS.iter().all(|of| schema.contains_key(*of));
    let all_of = || parts(schema, "allOf");
    // Each of these would be closed on its own.
    let defining = usize::from(is_object_schema(schema))
        + UNIONS
            .iter()
            .filter(|of| parts(schema, of).any(defines_properties))
            .count()
        + all_of().filter(|part| defines_properties(part)).count();
    let is_closed = schema.contains_key("additionalProperties")
        || all_of().any(|part| part.contains_key("additionalProperties"));
    if is_closed || !(has_both || defining > 1) {
        return;
    }

    let is_moved = |key: &str| {
        matches!(key, "type" | "properties" | "required" | "allOf")
            || UNIONS.contains(&key)
    };
    let moved: Map<_, _> = schema
        .iter()
        .filter(|(key, _)| is_moved(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let Some(mut branches) = alternatives(moved) else {
        return;
    };

    // Drained to keep the order, as in `sanitize_for_anthropic`.
    let old = std::mem::take(schema);
    if branches.len() == 1 {
        let rest = old.into_iter().filter(|(key, _)| !is_moved(key));
        let only = branches.pop().unwrap_or_default();
        *schema = merge_schemas(rest.collect(), only);
        return;
    }
    let branches = branches.into_iter().map(Value::Object).collect();
    let mut union = Some(Value::Array(branches));
    for (key, value) in old {
        if !is_moved(&key) {
            schema.insert(key, value);
        } else if (key == "allOf" || UNIONS.contains(&key.as_str()))
            && let Some(union) = union.take()
        {
            schema.insert("anyOf".to_owned(), union);
        }
    }
}

/// The schemas that `schema` lists under `keyword`.
fn parts<'a>(
    schema: &'a serde_json::Map<String, serde_json::Value>,
    keyword: &str,
) -> impl Iterator<Item = &'a serde_json::Map<String, serde_json::Value>> {
    schema
        .get(keyword)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_object)
}

/// Whether closing `schema` would shut out properties beside it.
fn defines_properties(
    schema: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    is_object_schema(schema)
        || ["anyOf", "oneOf", "allOf"]
            .iter()
            .any(|of| parts(schema, of).any(defines_properties))
}

/// Schemas without a union, of which one fits whatever fits `schema`. `None`
/// if a part is a `$ref` or no object, or there are more than
/// [`MOST_BRANCHES`].
fn alternatives(
    schema: serde_json::Map<String, serde_json::Value>,
) -> Option<Vec<serde_json::Map<String, serde_json::Value>>> {
    use serde_json::{Map, Value};

    if schema.contains_key("$ref") {
        return None;
    }
    let (combined, own): (Map<_, _>, Map<_, _>) = schema
        .into_iter()
        .partition(|(key, _)| key == "allOf" || UNIONS.contains(&key.as_str()));
    let mut all = vec![own];
    for (key, schemas) in combined {
        let Value::Array(schemas) = schemas else {
            return None;
        };
        let schemas = schemas
            .into_iter()
            .map(|schema| match schema {
                Value::Object(schema) => alternatives(schema),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        // Every one of an `allOf` has to fit, and any one of a union.
        let unions = match key.as_str() {
            "allOf" => schemas,
            _ => vec![schemas.concat()],
        };
        for union in unions {
            if all.len().saturating_mul(union.len()) > MOST_BRANCHES {
                return None;
            }
            all = all
                .iter()
                .flat_map(|ours| {
                    union.iter().map(|theirs| {
                        merge_schemas(ours.clone(), theirs.clone())
                    })
                })
                .collect();
        }
    }
    Some(all)
}

/// The `type` of what fits both, if there is one.
fn common_type(
    ours: &serde_json::Value,
    theirs: &serde_json::Value,
) -> Option<serde_json::Value> {
    let list = |kinds: &serde_json::Value| match kinds {
        serde_json::Value::Array(kinds) => kinds.clone(),
        kind => vec![kind.clone()],
    };
    let theirs = list(theirs);
    let mut common = list(ours);
    common.retain(|kind| theirs.contains(kind));
    match common.len() {
        0 | 1 => common.pop(),
        _ => Some(common.into()),
    }
}

/// The schema of what fits both `ours` and `theirs`. Required properties come
/// first, as [`ToolArgs::definition`](crate::tool::ToolArgs::definition) wants
/// them. If they say different things under a keyword that can't be combined,
/// it is an `allOf` of the two, which the API refuses if nothing fits both.
fn merge_schemas(
    ours: serde_json::Map<String, serde_json::Value>,
    theirs: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::{Map, Value};

    let conflicts = theirs.iter().any(|(key, theirs)| {
        ours.get(key).is_some_and(|ours| match key.as_str() {
            "properties" | "required" | "title" | "description" => false,
            "type" => common_type(ours, theirs).is_none(),
            _ => ours != theirs,
        })
    });
    if conflicts {
        let both = vec![Value::Object(ours), Value::Object(theirs)];
        return Map::from_iter([("allOf".to_owned(), both.into())]);
    }

    let mut merged = ours;
    for (key, value) in theirs {
        match (key.as_str(), merged.get_mut(&key), value) {
            (
                "properties",
                Some(Value::Object(ours)),
                Value::Object(theirs),
            ) => {
                for (name, schema) in theirs {
                    let schema = match ours.get(&name) {
                        Some(other) if *other != schema => {
                            let both = vec![other.clone(), schema];
                            Map::from_iter([("allOf".to_owned(), both.into())])
                                .into()
                        }
                        _ => schema,
                    };
                    ours.insert(name, schema);
                }
            }
            ("required", Some(Value::Array(ours)), Value::Array(theirs)) => {
                for name in theirs {
                    if !ours.contains(&name) {
                        ours.push(name);
                    }
                }
            }
            ("type", Some(ours), theirs) => {
                // There is one: see `conflicts`.
                if let Some(common) = common_type(ours, &theirs) {
                    *ours = common;
                }
            }
            (
                "title" | "description",
                Some(Value::String(ours)),
                Value::String(theirs),
            ) => {
                if *ours != theirs {
                    ours.push('\n');
                    ours.push_str(&theirs);
                }
            }
            (_, _, value) => {
                merged.insert(key, value);
            }
        }
    }

    let required = merged.get("required").cloned().unwrap_or_default();
    let is_required = |name: &String| {
        let mut names = required.as_array().into_iter().flatten();
        names.any(|required| required == name.as_str())
    };
    if let Some(Value::Object(properties)) = merged.get_mut("properties") {
        let (first, last): (Map<_, _>, Map<_, _>) = std::mem::take(properties)
            .into_iter()
            .partition(|(name, _)| is_required(name));
        *properties = first.into_iter().chain(last).collect();
    }
    merged
}

/// Add `schemas`, a list or a single one, to what `out` says under `allOf`.
fn add_all_of(
    out: &mut serde_json::Map<String, serde_json::Value>,
    schemas: serde_json::Value,
) {
    let list = |schemas| match schemas {
        serde_json::Value::Array(schemas) => schemas,
        schema => vec![schema],
    };
    match out.get_mut("allOf") {
        Some(all) => {
            let mut both = list(all.take());
            both.extend(list(schemas));
            *all = both.into();
        }
        None => {
            out.insert("allOf".to_owned(), list(schemas).into());
        }
    }
}

/// Recursively transform a JSON Schema produced by [`schemars`] into the
/// subset Anthropic's structured output accepts. Exposed publicly so
/// callers who construct schemas manually can apply the same fixups; the
/// transform is idempotent and safe to re-apply.
///
/// Mutations, per [Anthropic's limits]:
///
/// * Adds `additionalProperties: false` to every object schema that
///   doesn't already set it — Anthropic requires it to be explicitly
///   `false` on all objects. A map's (`HashMap<String, T>`), which has a
///   schema there, is left as it is, and Anthropic refuses it.
/// * Moves an object's properties into the branches of an `anyOf` or `oneOf`
///   beside them, as a `#[serde(flatten)]`ed enum has: closed each on its own,
///   no object would fit both. Two such enums become one `anyOf` with a branch
///   for each combination, up to 1000; more are left as an `allOf`, which
///   Anthropic refuses. Not into a `$ref`, where nothing then fits: leave
///   `schema-inline` on, and don't flatten a recursive enum.
/// * Renames `oneOf` → `anyOf`. Anthropic supports `anyOf` but not
///   `oneOf`; for schemars-emitted enum schemas the variants are
///   mutually exclusive by construction so the two are semantically
///   equivalent on a per-value basis (any value that matches exactly
///   one subschema also matches at least one). An `anyOf` beside it takes it
///   into its branches, as above. If it can't, the `oneOf` goes into an
///   `allOf`, which Anthropic refuses.
/// * Removes numeric constraints: `minimum`, `maximum`,
///   `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`.
/// * Removes string constraints: `minLength`, `maxLength`, which Anthropic
///   accepts but doesn't enforce.
/// * Removes array constraints other than `minItems: 0 | 1`: `maxItems`,
///   `uniqueItems`, and `minItems` when it is outside `{0, 1}`.
/// * Removes keywords that are not JSON Schema, which models later than
///   Claude 5.5 answer with a 400 naming the keyword ([later models]):
///   OpenAPI's `example` and any `x-` extension (`x-order`, …). They are
///   annotations, so nothing the schema requires is lost.
/// * Rewrites OpenAPI's `nullable: true` as JSON Schema, keeping its
///   meaning: `"null"` joins the `type`, or, where the schema has `enum`,
///   `const` or `allOf` or no `type`, the schema becomes one branch of an
///   `anyOf` beside `{"type": "null"}`. `nullable: false` is removed.
///
/// Only keywords are touched. A property that happens to be *named*
/// `minimum`, `example` or `nullable` is a property, and the values of
/// `default`, `const`, `enum` and `examples` are data: both are left as
/// they are.
///
/// Leaves supported keywords (`required`, `properties`, `items`, `enum`,
/// `const`, `anyOf`, `allOf`, `$ref`, `$defs`, `description`, `title`,
/// string `format`, `pattern`, `default`) untouched.
///
/// **Key order is preserved.** That matters: Anthropic's constrained
/// decoders generate object fields in `properties` order, so this must not
/// disturb it (`oneOf` is renamed in place rather than moved to the end;
/// only `additionalProperties` is appended). With the default-on
/// `schema-order` feature that order is the struct's declaration order.
/// Note `#[serde(flatten)]` is excluded from the guarantee — schemars merges
/// flattened subschemas through its own map surgery, which is not ours to
/// promise.
///
/// [`schemars`]: https://docs.rs/schemars
/// [Anthropic's limits]: <https://platform.claude.com/docs/en/build-with-claude/structured-outputs/schema-rules#json-schema-limitations>
/// [later models]: <https://platform.claude.com/docs/en/build-with-claude/structured-outputs/schema-rules#nonstandard-keywords>
pub fn sanitize_for_anthropic(value: &mut serde_json::Value) {
    /// Keywords Anthropic rejects on any subschema.
    const UNSUPPORTED: &[&str] = &[
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "multipleOf",
        "minLength",
        "maxLength",
        "maxItems",
        "uniqueItems",
        // Not JSON Schema (OpenAPI): a 400 on models later than Claude 5.5.
        "example",
    ];
    /// Keywords whose value maps *names* to subschemas. The names are not
    /// keywords: a property called `minimum` must survive.
    const NAMED_SUBSCHEMAS: &[&str] =
        &["properties", "patternProperties", "$defs", "definitions"];
    /// Keywords whose value is data, not a schema.
    const DATA: &[&str] = &["default", "const", "enum", "examples"];

    match value {
        serde_json::Value::Object(map) => {
            distribute_over_branches(map);
            // Computed before the drain empties `map`. Neither `type` nor
            // `properties` is in UNSUPPORTED, so this is equivalent to the
            // post-removal check it replaces.
            let is_object_schema = is_object_schema(map);
            let has_additional = map.contains_key("additionalProperties");
            let has_any_of = map.contains_key("anyOf");
            let nullable = map
                .get("nullable")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);

            // Rebuilt rather than mutated in place, to preserve key order.
            // `serde_json::Map::remove` is `swap_remove` under the
            // `preserve_order` backend (see the `schema-order` feature): it
            // moves the *last* entry into the removed slot, so stripping a
            // keyword would scramble the surrounding properties. The
            // order-preserving `shift_remove` is itself gated on that
            // feature and so cannot be called unconditionally. Draining
            // into a fresh map sidesteps both: it is order-preserving under
            // either backend, and it lets the `oneOf` rewrite happen in
            // place instead of relocating the key to the end.
            let mut out = serde_json::Map::with_capacity(map.len());
            for (key, value) in std::mem::take(map) {
                match key.as_str() {
                    k if UNSUPPORTED.contains(&k) => {}
                    // OpenAPI's `nullable` is rewritten below; `x-`
                    // extensions are annotations.
                    "nullable" => {}
                    k if k.starts_with("x-") => {}
                    // `minItems` is only supported for values 0 or 1; drop
                    // it otherwise.
                    "minItems" if value.as_u64().is_some_and(|n| n > 1) => {}
                    // schemars emits `oneOf` for enum variants; Anthropic
                    // accepts `anyOf` only. For mutually-exclusive
                    // subschemas (the only shape schemars produces here)
                    // the two are equivalent. Both have to fit where an
                    // `anyOf` is present already.
                    "oneOf" if has_any_of => {
                        let union = [("anyOf".to_owned(), value)];
                        add_all_of(
                            &mut out,
                            serde_json::Map::from_iter(union).into(),
                        );
                    }
                    "oneOf" => {
                        out.insert("anyOf".to_owned(), value);
                    }
                    "allOf" if has_any_of => add_all_of(&mut out, value),
                    _ => {
                        out.insert(key, value);
                    }
                }
            }
            if is_object_schema && !has_additional {
                out.insert(
                    "additionalProperties".to_string(),
                    serde_json::Value::Bool(false),
                );
            }
            for (key, value) in out.iter_mut() {
                match (key.as_str(), value) {
                    (k, _) if DATA.contains(&k) => {}
                    (k, serde_json::Value::Object(named))
                        if NAMED_SUBSCHEMAS.contains(&k) =>
                    {
                        named.values_mut().for_each(sanitize_for_anthropic);
                    }
                    (_, value) => sanitize_for_anthropic(value),
                }
            }
            if nullable {
                let null = || serde_json::Value::from("null");
                let wrap = ["enum", "const", "allOf"]
                    .iter()
                    .any(|keyword| out.contains_key(*keyword));
                match out.get_mut("type") {
                    Some(serde_json::Value::String(kind)) if !wrap => {
                        if kind != "null" {
                            let kind = std::mem::take(kind);
                            // Can't panic: `get_mut` just found the key.
                            out["type"] = vec![kind.into(), null()].into();
                        }
                    }
                    Some(serde_json::Value::Array(kinds)) if !wrap => {
                        if !kinds.contains(&null()) {
                            kinds.push(null());
                        }
                    }
                    _ => {
                        let mut either = serde_json::Map::new();
                        let mut none = serde_json::Map::new();
                        none.insert("type".to_owned(), null());
                        either.insert(
                            "anyOf".to_owned(),
                            vec![
                                serde_json::Value::Object(out),
                                serde_json::Value::Object(none),
                            ]
                            .into(),
                        );
                        out = either;
                    }
                }
            }
            *map = out;
        }
        serde_json::Value::Array(items) => {
            for item in items {
                sanitize_for_anthropic(item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Assert `keys` appear in `json` in the given order.
    ///
    /// Deliberately asserts on the *rendered string*, not on a re-parsed
    /// [`serde_json::Value`]: under the `preserve_order` backend `Map`'s
    /// `PartialEq` is order-*insensitive* and its iteration order depends on
    /// the backend, so a `Value`-level assertion is structurally blind to
    /// exactly the regression these tests exist to catch. The bytes are the
    /// only honest evidence of wire order.
    #[cfg(feature = "schema-order")]
    fn assert_key_order(json: &str, keys: &[&str]) {
        let offsets: Vec<usize> = keys
            .iter()
            .map(|k| {
                json.find(&format!("\"{k}\":"))
                    .unwrap_or_else(|| panic!("key {k:?} missing in {json}"))
            })
            .collect();
        assert!(
            offsets.windows(2).all(|w| w[0] < w[1]),
            "expected key order {keys:?}, got offsets {offsets:?} in {json}"
        );
    }

    #[test]
    fn serde_roundtrip() {
        let cfg = OutputConfig::json_schema(json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"],
            "additionalProperties": false,
        }));
        let wire = serde_json::to_value(&cfg).unwrap();
        assert_eq!(
            wire,
            json!({
                "format": {
                    "type": "json_schema",
                    "schema": {
                        "type": "object",
                        "properties": { "name": { "type": "string" } },
                        "required": ["name"],
                        "additionalProperties": false,
                    }
                }
            })
        );
        let back: OutputConfig = serde_json::from_value(wire).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn effort_only_config_omits_format() {
        let cfg = OutputConfig::effort(Effort::Medium);
        assert_eq!(
            serde_json::to_value(&cfg).unwrap(),
            json!({ "effort": "medium" }),
            "effort-only config must not emit a format key"
        );
        assert_eq!(
            serde_json::from_value::<OutputConfig>(json!({"effort": "medium"}))
                .unwrap(),
            cfg
        );
    }

    #[test]
    fn effort_levels_serialize_lowercase() {
        for (effort, wire) in [
            (Effort::Low, "low"),
            (Effort::Medium, "medium"),
            (Effort::High, "high"),
            (Effort::XHigh, "xhigh"),
            (Effort::Max, "max"),
        ] {
            assert_eq!(
                serde_json::to_value(&effort).unwrap(),
                json!(wire),
                "{effort:?} should serialize as {wire:?}"
            );
        }
    }

    #[test]
    fn effort_custom_round_trips() {
        // An unknown level deserializes to `Other`, serializes back verbatim,
        // and a known string still resolves to its unit variant.
        let custom: Effort = serde_json::from_value(json!("ultra")).unwrap();
        assert_eq!(custom, Effort::Other("ultra".into()));
        assert_eq!(serde_json::to_value(&custom).unwrap(), json!("ultra"));
        assert_eq!(custom.as_str(), "ultra");

        let known: Effort = serde_json::from_value(json!("xhigh")).unwrap();
        assert_eq!(known, Effort::XHigh);

        // `Other` is usable on a request, not just readable from a model.
        let cfg = OutputConfig::effort(Effort::from("ultra"));
        assert_eq!(
            serde_json::to_value(&cfg).unwrap(),
            json!({ "effort": "ultra" })
        );
    }

    /// The body the API took on 2026-12-23 (`requests/task_budget.json`).
    #[test]
    fn task_budget_matches_the_captured_request() {
        let captured: serde_json::Value = serde_json::from_str(include_str!(
            "../../test/data/requests/task_budget.json"
        ))
        .unwrap();
        let config = OutputConfig::effort(Effort::Low)
            .with_task_budget(TaskBudget::tokens(20_000).remaining(15_000));
        let sent = serde_json::to_value(&config).unwrap();
        assert_eq!(sent, captured["output_config"]);
        assert_eq!(
            serde_json::from_value::<OutputConfig>(sent).unwrap(),
            config
        );
        assert_eq!(
            serde_json::to_value(TaskBudget::from(20_000)).unwrap(),
            json!({"type": "tokens", "total": 20_000})
        );
    }

    #[test]
    fn overlay_composes_format_and_effort() {
        // format set first, effort overlaid: both survive.
        let mut cfg = OutputConfig::json_schema(json!({"type": "object"}));
        cfg.overlay(OutputConfig::effort(Effort::Low));
        assert!(cfg.format.is_some());
        assert_eq!(cfg.effort, Some(Effort::Low));

        // effort set first, format overlaid: both survive.
        let mut cfg = OutputConfig::effort(Effort::Max);
        cfg.overlay(OutputConfig::json_schema(json!({"type": "object"})));
        assert!(cfg.format.is_some());
        assert_eq!(cfg.effort, Some(Effort::Max));

        // A budget joins both, and nothing it leaves unset is lost.
        cfg.overlay(TaskBudget::tokens(20_000).into());
        assert_eq!(cfg.task_budget, Some(TaskBudget::from(20_000)));
        assert_eq!(cfg.effort, Some(Effort::Max));
        assert!(cfg.format.is_some());
    }

    #[test]
    fn from_value_treats_input_as_schema() {
        let schema = json!({"type": "object", "properties": {}});
        let cfg: OutputConfig = schema.clone().into();
        let Some(OutputFormat::JsonSchema(JsonSchemaFormat { schema: inner })) =
            &cfg.format
        else {
            panic!("expected json_schema format, got {:?}", cfg.format);
        };
        assert_eq!(inner, &schema);
    }

    #[test]
    fn from_format() {
        let fmt = JsonSchemaFormat {
            schema: json!({"type": "object"}),
        };
        let cfg: OutputConfig = fmt.clone().into();
        let Some(OutputFormat::JsonSchema(got)) = &cfg.format else {
            panic!("expected json_schema format, got {:?}", cfg.format);
        };
        assert_eq!(got, &fmt);
    }

    #[test]
    fn is_variant_helper() {
        let cfg = OutputConfig::json_schema(json!({}));
        assert!(cfg.format.unwrap().is_json_schema());
    }

    #[test]
    fn for_type_emits_additional_properties_false() {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Sample {
            name: String,
            count: u32,
        }

        let cfg = OutputConfig::for_type::<Sample>();
        let Some(OutputFormat::JsonSchema(JsonSchemaFormat { schema })) =
            &cfg.format
        else {
            panic!("expected json_schema format, got {:?}", cfg.format);
        };
        // The top-level object must have additionalProperties: false.
        assert_eq!(
            schema.get("additionalProperties"),
            Some(&serde_json::Value::Bool(false)),
            "schema missing additionalProperties: false — got {schema:#}"
        );
        // And the top-level object has the expected properties.
        let props = schema.get("properties").unwrap().as_object().unwrap();
        assert!(props.contains_key("name"));
        assert!(props.contains_key("count"));
    }

    /// Live end-to-end smoke test against the Anthropic API. Requires
    /// `api.key` in the crate root and the `client` feature. Run with
    /// `cargo test -p misanthropic --features client -- --ignored live`.
    ///
    /// Validates that the serialized `output_config` is accepted by the
    /// API and that the response round-trips through
    /// [`Message::json::<T>()`](crate::response::Message::json) into a
    /// typed struct.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "live — requires API key at misanthropic/api.key"]
    async fn live_structured_output_roundtrip() {
        use crate::prompt::message::{Content, Role};
        use crate::{Client, Id, Prompt};

        #[derive(schemars::JsonSchema, serde::Deserialize, Debug)]
        #[allow(dead_code)]
        struct CapitalFact {
            country: String,
            capital: String,
            population_millions: u32,
        }

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();

        let prompt = Prompt::default()
            .model(Id::Haiku45)
            .structured_output::<CapitalFact>()
            .add_message((
                Role::User,
                Content::text("Give me a capital-fact entry for France."),
            ))
            .unwrap();

        let response = crate::utils::retry_transient(
            "live_structured_output_roundtrip",
            || client.message(&prompt),
        )
        .await
        .expect("API call");
        let fact: CapitalFact = response
            .json()
            .expect("json() should parse structured output");
        // We don't hard-code the answer — just assert the fields are
        // populated. The grammar guarantees shape, not content.
        assert_eq!(fact.country.to_lowercase(), "france");
        assert!(
            !fact.capital.is_empty(),
            "capital should be populated: {fact:?}"
        );
    }

    #[test]
    fn for_type_strips_unsupported_numeric_keywords() {
        // u32 makes schemars emit `minimum: 0`, which Anthropic rejects.
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct NumericFields {
            count: u32,
            tolerance: f64,
        }

        let cfg = OutputConfig::for_type::<NumericFields>();
        let wire = serde_json::to_string(&cfg).unwrap();
        for kw in [
            "minimum",
            "maximum",
            "exclusiveMinimum",
            "exclusiveMaximum",
            "multipleOf",
            "minLength",
            "maxLength",
        ] {
            assert!(
                !wire.contains(&format!("\"{kw}\"")),
                "expected {kw:?} to be stripped, got {wire}"
            );
        }
    }

    #[test]
    fn for_type_rewrites_one_of_to_any_of_for_enums_with_descriptions() {
        // schemars emits `oneOf` when enum variants carry per-variant
        // metadata (doc comments become descriptions). Anthropic rejects
        // `oneOf` but accepts `anyOf`; `sanitize_for_anthropic` rewrites
        // the key. Plain unit-variant enums without docs emit a flat
        // `{"type": "string", "enum": [...]}` instead — no rewrite
        // needed there.
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        enum Category {
            /// A new feature.
            Feat,
            /// A bug fix.
            Fix,
            /// Internal rework.
            Refactor,
        }

        let cfg = OutputConfig::for_type::<Category>();
        let wire = serde_json::to_string(&cfg).unwrap();
        assert!(
            !wire.contains("\"oneOf\""),
            "oneOf must be rewritten to anyOf, got {wire}"
        );
        assert!(
            wire.contains("\"anyOf\""),
            "expected anyOf to replace oneOf, got {wire}"
        );
    }

    #[test]
    fn sanitize_keeps_a_one_of_beside_an_any_of() {
        // What fits both, in one `anyOf`.
        let mut schema = json!({
            "description": "d",
            "anyOf": [{"type": ["string", "null"], "description": "a"}],
            "oneOf": [
                {"type": "string", "description": "b"},
                {"type": "null"},
            ],
        });
        sanitize_for_anthropic(&mut schema);
        assert_eq!(
            schema,
            json!({"description": "d", "anyOf": [
                {"type": "string", "description": "a\nb"},
                {"type": "null", "description": "a"},
            ]})
        );

        // Nothing fits both, or a `$ref` can't be merged: an `allOf`, for
        // the API to refuse.
        let (string, integer) =
            (json!({"type": "string"}), json!({"type": "integer"}));
        let mut schema = json!({"anyOf": [string], "oneOf": [integer]});
        sanitize_for_anthropic(&mut schema);
        assert_eq!(schema, json!({"allOf": [string, integer]}));

        let reference = json!({"$ref": "#/$defs/a"});
        for mut schema in [
            json!({"anyOf": [reference], "allOf": [string], "oneOf": [string]}),
            json!({"oneOf": [string], "anyOf": [reference], "allOf": [string]}),
        ] {
            sanitize_for_anthropic(&mut schema);
            assert_eq!(schema["anyOf"], json!([reference]));
            let all = schema["allOf"].as_array().unwrap();
            assert_eq!(all.len(), 2, "{schema:#}");
            assert!(all.contains(&string), "{schema:#}");
            assert!(all.contains(&json!({"anyOf": [string]})), "{schema:#}");
            assert!(schema.get("oneOf").is_none());
        }
    }

    /// Every combination would be 2^64 branches.
    #[test]
    fn sanitize_does_not_multiply_without_end() {
        let union = json!({"oneOf": [
            {"type": "object", "properties": {"a": {"type": "string"}}},
            {"type": "object", "properties": {"b": {"type": "string"}}},
        ]});
        let mut schema = json!({"allOf": vec![union; 64]});
        sanitize_for_anthropic(&mut schema);
        assert_eq!(schema["allOf"].as_array().unwrap().len(), 64);
    }

    /// A keyword is stripped; a property with a keyword's name is not, and
    /// neither is data under `default`, `const`, `enum` or `examples`.
    /// Before 2026-12-22 the walk made no difference: a field named
    /// `minimum` vanished from `properties` while staying in `required`.
    #[test]
    fn sanitize_strips_keywords_not_property_names_or_data() {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "minimum": {"type": "integer", "minimum": 1},
                "maxItems": {"type": "integer"},
                "example": {"type": "string", "example": "x"},
                "nullable": {"type": "boolean"},
                "x-ray": {"type": "string", "x-order": 2},
                "range": {
                    "type": "object",
                    "properties": {"maximum": {"type": "number"}},
                    "default": {"maximum": 3, "x-keep": true}
                }
            },
            "required": ["minimum", "maxItems", "example", "nullable"],
            "$defs": {"uniqueItems": {"type": "string", "maxLength": 4}},
            "examples": [{"minimum": 1, "example": "kept"}],
            "x-order": 1
        });
        sanitize_for_anthropic(&mut schema);
        assert_eq!(
            schema,
            json!({
                "type": "object",
                "properties": {
                    "minimum": {"type": "integer"},
                    "maxItems": {"type": "integer"},
                    "example": {"type": "string"},
                    "nullable": {"type": "boolean"},
                    "x-ray": {"type": "string"},
                    "range": {
                        "type": "object",
                        "properties": {"maximum": {"type": "number"}},
                        "default": {"maximum": 3, "x-keep": true},
                        "additionalProperties": false
                    }
                },
                "required": ["minimum", "maxItems", "example", "nullable"],
                "$defs": {"uniqueItems": {"type": "string"}},
                "examples": [{"minimum": 1, "example": "kept"}],
                "additionalProperties": false
            })
        );
    }

    /// OpenAPI's `nullable: true` keeps its meaning as JSON Schema, the
    /// way Anthropic's "Structured outputs on later models" page says to
    /// write it (read 2026-12-22).
    #[test]
    fn sanitize_rewrites_nullable() {
        let rewritten = |mut schema: serde_json::Value| {
            sanitize_for_anthropic(&mut schema);
            let again = {
                let mut again = schema.clone();
                sanitize_for_anthropic(&mut again);
                again
            };
            assert_eq!(schema, again, "not idempotent");
            schema
        };
        assert_eq!(
            rewritten(json!({"type": "string", "nullable": true})),
            json!({"type": ["string", "null"]})
        );
        assert_eq!(
            rewritten(json!({"type": ["string", "null"], "nullable": true})),
            json!({"type": ["string", "null"]})
        );
        assert_eq!(
            rewritten(json!({"type": "string", "nullable": false})),
            json!({"type": "string"})
        );
        assert_eq!(
            rewritten(json!({
                "type": "string", "enum": ["a", "b"], "nullable": true
            })),
            json!({"anyOf": [
                {"type": "string", "enum": ["a", "b"]},
                {"type": "null"}
            ]})
        );
        assert_eq!(
            rewritten(json!({"$ref": "#/$defs/A", "nullable": true})),
            json!({"anyOf": [{"$ref": "#/$defs/A"}, {"type": "null"}]})
        );
    }

    #[test]
    fn sanitize_is_idempotent() {
        let mut schema = serde_json::json!({
            "type": "object",
            "properties": {
                "count": { "type": "integer", "minimum": 0 }
            },
            "required": ["count"],
        });
        sanitize_for_anthropic(&mut schema);
        let once = schema.clone();
        sanitize_for_anthropic(&mut schema);
        // Compared as strings, not `Value`s: under the `preserve_order`
        // backend `Map: PartialEq` ignores key order, so a `Value`
        // comparison would pass even if the second pass reshuffled the
        // object. Byte-for-byte is the stronger claim and is correct under
        // either backend.
        assert_eq!(
            schema.to_string(),
            once.to_string(),
            "sanitize_for_anthropic must be idempotent, byte for byte"
        );
        // And the output should lack `minimum` and set additionalProperties.
        assert!(
            schema
                .to_string()
                .contains("\"additionalProperties\":false")
        );
        assert!(!schema.to_string().contains("\"minimum\""));
    }

    #[test]
    fn for_type_recurses_into_nested_objects() {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Inner {
            x: i32,
        }
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Outer {
            inner: Inner,
        }

        let cfg = OutputConfig::for_type::<Outer>();
        let wire = serde_json::to_string(&cfg).unwrap();
        // Every object schema we emitted should carry the flag. Simpler to
        // assert on the string: the substring must appear for each object.
        let count = wire.matches("\"additionalProperties\":false").count();
        assert!(
            count >= 2,
            "expected additionalProperties:false on outer + inner, got {count} in {wire}"
        );
    }

    /// Declaration order must survive `schemars` → `serde_json` → the wire.
    /// Anthropic's constrained decoders generate fields in `properties`
    /// order, so this is the property that makes "put the summary field
    /// first so the model writes it first" actually work.
    #[test]
    #[cfg(feature = "schema-order")]
    fn for_type_preserves_declaration_order() {
        // Strictly reverse-alphabetical, so a regression to the sorted
        // backend produces the exact reverse rather than a near-miss.
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Reversed {
            zulu: String,
            yankee: u32,
            xray: bool,
            whiskey: Vec<String>,
        }

        let wire = serde_json::to_string(&OutputConfig::for_type::<Reversed>())
            .unwrap();
        assert_key_order(&wire, &["zulu", "yankee", "xray", "whiskey"]);
    }

    /// The loud regression guard for [`sanitize_for_anthropic`]. Five
    /// stripped keywords are interleaved *between* survivors, so a
    /// regression to `Map::remove` (== `swap_remove` under `preserve_order`)
    /// drags the trailing `title` forward past several of them.
    #[test]
    #[cfg(feature = "schema-order")]
    fn sanitize_preserves_order_across_multiple_removals() {
        let mut schema = json!({
            "type": "object",
            "maxLength": 10,
            "properties": {
                "zulu": { "type": "string", "maxLength": 4 },
                "alpha": { "type": "integer", "minimum": 0 },
            },
            "minimum": 1,
            "required": ["zulu", "alpha"],
            "maxItems": 3,
            "description": "d",
            "uniqueItems": true,
            "minItems": 7,
            "title": "t",
        });
        sanitize_for_anthropic(&mut schema);
        let wire = serde_json::to_string(&schema).unwrap();

        assert_key_order(
            &wire,
            &["type", "properties", "required", "description", "title"],
        );
        // Order survives the recursion into nested objects too.
        assert_key_order(&wire, &["zulu", "alpha"]);
        for gone in [
            "maxLength",
            "minimum",
            "maxItems",
            "uniqueItems",
            "minItems",
        ] {
            assert!(
                !wire.contains(&format!("\"{gone}\":")),
                "expected {gone:?} stripped, got {wire}"
            );
        }
    }

    /// `anyOf` must land where `oneOf` was, not at the end of the object.
    #[test]
    #[cfg(feature = "schema-order")]
    fn sanitize_renames_one_of_in_place() {
        let mut schema = json!({
            "description": "a category",
            "oneOf": [{ "const": "feat" }, { "const": "fix" }],
            "title": "Category",
        });
        sanitize_for_anthropic(&mut schema);
        let wire = serde_json::to_string(&schema).unwrap();
        assert_key_order(&wire, &["description", "anyOf", "title"]);
        assert!(!wire.contains("oneOf"), "oneOf survived: {wire}");
    }

    // --- `schema_for` reference inlining -------------------------------
    //
    // The regression guard for <https://github.com/mdegans/misanthropic/issues/147>:
    // a `$ref` that reaches Anthropic under `strict` is silently mis-decoded,
    // so the crate's derived schemas must not contain one. Each shape below is
    // a way `schemars` reaches for `$defs`.

    /// A fieldless enum — the shape that cost an agora council vote. `schemars`
    /// hoists it to `$defs` and leaves a bare `$ref` at the use site.
    #[derive(schemars::JsonSchema)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code)]
    enum Stance {
        Approve,
        Reject,
        Abstain,
    }

    /// A named struct, reached four ways: directly, through `Vec`, through
    /// `Option`, and a second time to share one `$def` between two fields.
    #[derive(schemars::JsonSchema)]
    #[allow(dead_code)]
    struct Concern {
        summary: String,
        blocking: bool,
    }

    #[derive(schemars::JsonSchema)]
    #[allow(dead_code)]
    struct Vote {
        rationale: String,
        concerns: Vec<Concern>,
        chief_concern: Option<Concern>,
        stance: Stance,
    }

    /// Fieldless enum, nested struct, `Vec<T>`, `Option<T>`, and a `$def`
    /// shared by two fields — none of them may leave a `$ref` behind.
    #[test]
    #[cfg(feature = "schema-inline")]
    fn schema_for_inlines_every_ref_shape() {
        let schema = schema_for::<Vote>();
        let wire = serde_json::to_string(&schema).unwrap();

        assert!(!contains_ref(&schema), "$ref survived: {wire}");
        // Structurally, not by substring — these types' own doc comments
        // mention `$defs`, and those land in `description`.
        assert!(
            !schema.as_object().is_some_and(|m| m.contains_key("$defs")),
            "$defs survived: {wire}"
        );

        // Inlined in place, not merely deleted: the enum's values and the
        // shared struct's fields are present at their use sites. `Concern` is
        // referenced twice, so its duplication is the point.
        assert!(wire.contains("abstain"), "enum not inlined: {wire}");
        assert_eq!(
            wire.matches("\"summary\":").count(),
            2,
            "shared $def should be inlined at both use sites: {wire}"
        );
    }

    /// The feature's whole reason to exist is the `strict` grammar bug, so the
    /// opt-out has to actually opt out — this is the arm CI's no-default-features
    /// run covers.
    #[test]
    #[cfg(not(feature = "schema-inline"))]
    fn schema_for_keeps_refs_when_inlining_is_disabled() {
        let schema = schema_for::<Vote>();
        assert!(
            contains_ref(&schema),
            "schema-inline is off; $defs/$ref should be untouched: {}",
            serde_json::to_string(&schema).unwrap()
        );
    }

    /// Inlining splices into the `$ref`'s slot rather than appending, so
    /// declaration order — the thing that makes a reasoning-first args struct
    /// reason before it commits — survives it. `stance` is declared last and
    /// must stay last even though it is the field that got expanded.
    #[test]
    #[cfg(all(feature = "schema-inline", feature = "schema-order"))]
    fn schema_for_preserves_declaration_order_through_inlining() {
        let wire = serde_json::to_string(&schema_for::<Vote>()).unwrap();
        assert_key_order(
            &wire,
            &["rationale", "concerns", "chief_concern", "stance"],
        );
    }

    /// A schema with nothing to inline must come out byte-identical to one
    /// that never went near the inliner.
    #[test]
    #[cfg(feature = "schema-inline")]
    fn schema_for_is_byte_identical_when_there_is_nothing_to_inline() {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Flat {
            zulu: String,
            yankee: u32,
            xray: bool,
        }

        let inlined = serde_json::to_string(&schema_for::<Flat>()).unwrap();

        let mut plain = serde_json::to_value(schemars::schema_for!(Flat))
            .expect("schemars Schema always serializes");
        sanitize_for_anthropic(&mut plain);

        assert_eq!(inlined, serde_json::to_string(&plain).unwrap());
    }

    /// A recursive type cannot be inlined. `schemars` must fall back to a
    /// `$ref` rather than recursing forever — reaching the assertion at all is
    /// most of what this test checks. Anthropic rejects the `$defs` form of
    /// this outright (`400 Circular reference detected`), and
    /// `ToolArgs::definition` warns when it is paired with `strict`.
    #[test]
    fn schema_for_terminates_on_a_recursive_type() {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Node {
            name: String,
            children: Vec<Node>,
        }

        assert!(
            contains_ref(&schema_for::<Node>()),
            "a cycle cannot be inlined; expected a $ref fallback"
        );
    }

    #[test]
    fn contains_ref_finds_refs_at_any_depth() {
        assert!(!contains_ref(&json!({"type": "string"})));
        assert!(contains_ref(&json!({"$ref": "#/$defs/A"})));
        assert!(contains_ref(
            &json!({"properties": {"a": {"$ref": "#/$defs/A"}}})
        ));
        // Through an array — `anyOf`, `items` of a tuple, and so on.
        assert!(contains_ref(
            &json!({"anyOf": [{"type": "null"}, {"$ref": "#/$defs/A"}]})
        ));
        // A property *named* `$ref` is indistinguishable from the keyword at
        // this level and deliberately counts: the warning it drives is
        // advisory, and a false positive is cheaper than a silent mis-decode.
        assert!(contains_ref(&json!({"properties": {"$ref": {}}})));
    }

    /// Probe struct for the live generation-order tests. Fields are in
    /// strictly *reverse*-alphabetical declaration order so that "the model
    /// followed declaration order" and "the model followed the alphabetical
    /// order a `BTreeMap`-backed [`serde_json::Map`] emits" are maximally
    /// distinguishable — they are exact reverses of each other.
    #[cfg(feature = "client")]
    #[derive(schemars::JsonSchema, serde::Deserialize, Debug)]
    #[allow(dead_code)]
    struct Phonetic {
        /// A word starting with Z.
        zulu: String,
        /// A word starting with Y.
        yankee: String,
        /// A word starting with X.
        xray: String,
        /// A word starting with W.
        whiskey: String,
    }

    #[cfg(feature = "client")]
    const PHONETIC_FIELDS: [&str; 4] = ["zulu", "yankee", "xray", "whiskey"];

    /// Concatenate the raw text and tool-input deltas off a stream without
    /// ever parsing them.
    ///
    /// This deliberately does *not* use [`FilterExt::with_tool_use`]: that
    /// combinator swallows `input_json_delta` events and re-parses the
    /// accumulated input into a [`serde_json::Value`], which re-sorts the
    /// keys through the map backend and destroys exactly the evidence we
    /// are here to collect. The wire bytes are the only honest record of
    /// emission order.
    ///
    /// [`FilterExt::with_tool_use`]: crate::stream::FilterExt::with_tool_use
    #[cfg(feature = "client")]
    async fn raw_deltas(stream: crate::Stream) -> String {
        use crate::stream::{Delta, Event};
        use futures::StreamExt;

        let mut raw = String::new();
        let mut stream = Box::pin(stream);
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                Event::ContentBlockDelta {
                    delta: Delta::Json { partial_json },
                    ..
                } => raw.push_str(&partial_json),
                Event::ContentBlockDelta {
                    delta: Delta::Text { text },
                    ..
                } => raw.push_str(&text),
                _ => {}
            }
        }
        raw
    }

    /// Position of each field name in `raw`, in first-occurrence order.
    /// Returns `None` if any field is missing — which for an *optional*
    /// field is a real outcome (the model may simply omit it), not an error.
    #[cfg(feature = "client")]
    fn emission_order(
        raw: &str,
        fields: &[&'static str],
    ) -> Option<Vec<&'static str>> {
        let mut found: Vec<(usize, &'static str)> = Vec::new();
        for field in fields {
            found.push((raw.find(&format!("\"{field}\""))?, *field));
        }
        found.sort_unstable();
        Some(found.into_iter().map(|(_, f)| f).collect())
    }

    /// The sanitized schema this crate would put on the wire for `T`.
    #[cfg(feature = "client")]
    fn wire_schema<T: schemars::JsonSchema>() -> serde_json::Value {
        let mut schema =
            serde_json::to_value(schemars::schema_for!(T)).unwrap();
        sanitize_for_anthropic(&mut schema);
        schema
    }

    /// **Measures** whether Anthropic generates object fields in the order
    /// the schema declares them, across the three decoding paths that
    /// behave differently:
    ///
    /// 1. structured output (`output_config.format`) — constrained
    /// 2. tool use with `strict: true` — constrained
    /// 3. tool use without `strict` — unconstrained; the model is only
    ///    reading the schema as text
    ///
    /// This asserts nothing about ordering on purpose. It is an
    /// instrument, not a regression guard (those live in the offline tests
    /// above), and generation order is a property of Anthropic's decoder
    /// that they do not document — a hard assert here would redden `main`
    /// on the push-to-`main` coverage run for a stochastic reason. It
    /// prints a table; read it.
    ///
    /// Run with:
    /// `cargo test -p misanthropic --all-features -- --ignored --nocapture generation_order`
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "live — requires API key at misanthropic/api.key"]
    async fn live_generation_order() {
        use crate::prompt::message::{Content, Role};
        use crate::{Client, Id, Prompt, tool};

        let client = Client::new(crate::utils::load_api_key().await).unwrap();
        let ask = "Fill every field with a single word from the NATO \
                   phonetic alphabet.";

        // What we put on the wire, so the report is self-contained: today
        // `properties` is alphabetical while `required` is declaration
        // order, and that disagreement is what makes this run a
        // discriminator between the two hypotheses.
        let schema = wire_schema::<Phonetic>();
        eprintln!("\n=== wire schema ===\n{schema:#}\n");

        for model in [Id::Haiku45, Id::Sonnet46, Id::Sonnet5, Id::Opus5] {
            for strict in [None, Some(true), Some(false)] {
                let (label, prompt) = match strict {
                    None => (
                        "structured_output",
                        Prompt::default()
                            .model(model)
                            .structured_output::<Phonetic>()
                            .add_message((Role::User, Content::text(ask)))
                            .unwrap(),
                    ),
                    Some(strict) => {
                        let mut def =
                            tool::CustomMethodDef::builder("phonetic")
                                .description(
                                    "Record four phonetic-alphabet words.",
                                )
                                .schema(schema.clone())
                                .build()
                                .expect("tool definition");
                        def.strict(strict);
                        (
                            if strict {
                                "tool strict:true "
                            } else {
                                "tool strict:false"
                            },
                            Prompt::default()
                                .model(model)
                                .add_tool(def)
                                .tool_choice(tool::Choice::Method {
                                    name: "phonetic".into(),
                                    disable_parallel_tool_use: true,
                                })
                                .add_message((Role::User, Content::text(ask)))
                                .unwrap(),
                        )
                    }
                };

                // Three samples: one draw from a stochastic process is not
                // a measurement.
                for sample in 1..=3 {
                    let stream = crate::utils::retry_transient(
                        "live_generation_order",
                        || client.stream(&prompt),
                    )
                    .await
                    .expect("stream");

                    let raw = raw_deltas(stream).await;
                    let name = format!("{model:?}");
                    match emission_order(&raw, &PHONETIC_FIELDS) {
                        Some(order) => eprintln!(
                            "{name:<10} {label}  #{sample}  {}",
                            order.join(" → ")
                        ),
                        None => eprintln!(
                            "{name:<10} {label}  #{sample}  \
                             INCOMPLETE: {raw}"
                        ),
                    }
                }
            }
        }

        let mut alphabetical = PHONETIC_FIELDS;
        alphabetical.sort_unstable();
        eprintln!(
            "\ndeclaration order: {}\nalphabetical:      {}\n",
            PHONETIC_FIELDS.join(" → "),
            alphabetical.join(" → ")
        );
    }

    /// An *optional* field sitting between two required ones. `schemars`
    /// puts all three in `properties` in declaration order, but lists only
    /// `zulu` and `mike` in `required`.
    ///
    /// Mirrors `zam_tool()` in drama_llama's `tests/dialect_roundtrip.rs`,
    /// which asserts the same shape locally.
    #[cfg(feature = "client")]
    #[derive(schemars::JsonSchema, serde::Deserialize, Debug)]
    #[allow(dead_code)]
    struct Interleaved {
        /// A word starting with Z. Always provide this.
        zulu: String,
        /// A word starting with A. Optional, but provide it anyway.
        alpha: Option<String>,
        /// A word starting with M. Always provide this.
        mike: String,
    }

    #[cfg(feature = "client")]
    const INTERLEAVED_FIELDS: [&str; 3] = ["zulu", "alpha", "mike"];

    /// Does `required`-ness affect *position*?
    ///
    /// [`live_generation_order`] answers "which order" using a struct whose
    /// fields are all required, so it cannot see this. drama_llama's
    /// `grammar_compile.rs` module docs claim Anthropic hoists required
    /// properties ahead of optional ones ("required properties appear
    /// first, followed by optional properties") and flags it as a
    /// divergence from its own in-place layout. That claim is untested on
    /// both sides; this settles it.
    ///
    /// The two hypotheses are cleanly separable:
    ///
    /// * pure `properties` order → `zulu → alpha → mike`
    /// * required-hoisted        → `zulu → mike → alpha`
    ///
    /// An omitted `alpha` is a legitimate third outcome (it *is* optional),
    /// reported as `alpha omitted` rather than treated as a failure.
    ///
    /// Run with:
    /// `cargo test -p misanthropic --all-features -- --ignored --nocapture generation_order_optional`
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "live — requires API key at misanthropic/api.key"]
    async fn live_generation_order_optional() {
        use crate::prompt::message::{Content, Role};
        use crate::{Client, Id, Prompt, tool};

        let client = Client::new(crate::utils::load_api_key().await).unwrap();
        let ask = "Fill every field, including optional ones, with a single \
                   word from the NATO phonetic alphabet.";

        let schema = wire_schema::<Interleaved>();
        eprintln!("\n=== wire schema (interleaved optional) ===\n{schema:#}\n");

        for model in [Id::Haiku45, Id::Sonnet46, Id::Sonnet5, Id::Opus5] {
            for strict in [None, Some(true)] {
                let (label, prompt) = match strict {
                    None => (
                        "structured_output",
                        Prompt::default()
                            .model(model)
                            .structured_output::<Interleaved>()
                            .add_message((Role::User, Content::text(ask)))
                            .unwrap(),
                    ),
                    Some(strict) => {
                        let mut def =
                            tool::CustomMethodDef::builder("interleaved")
                                .description("Record three words.")
                                .schema(schema.clone())
                                // Interleaving is the point of the probe.
                                .build_unchecked();
                        def.strict(strict);
                        (
                            "tool strict:true ",
                            Prompt::default()
                                .model(model)
                                .add_tool(def)
                                .tool_choice(tool::Choice::Method {
                                    name: "interleaved".into(),
                                    disable_parallel_tool_use: true,
                                })
                                .add_message((Role::User, Content::text(ask)))
                                .unwrap(),
                        )
                    }
                };

                for sample in 1..=3 {
                    let stream = crate::utils::retry_transient(
                        "live_generation_order_optional",
                        || client.stream(&prompt),
                    )
                    .await
                    .expect("stream");

                    let raw = raw_deltas(stream).await;
                    let name = format!("{model:?}");
                    match emission_order(&raw, &INTERLEAVED_FIELDS) {
                        Some(order) => eprintln!(
                            "{name:<10} {label}  #{sample}  {}",
                            order.join(" → ")
                        ),
                        // `alpha` is optional; the model omitting it is a
                        // valid outcome, not a probe failure.
                        None => match emission_order(&raw, &["zulu", "mike"]) {
                            Some(order) => eprintln!(
                                "{name:<10} {label}  #{sample}  {} \
                                 (alpha omitted)",
                                order.join(" → ")
                            ),
                            None => eprintln!(
                                "{name:<10} {label}  #{sample}  \
                                 INCOMPLETE: {raw}"
                            ),
                        },
                    }
                }
            }
        }

        eprintln!(
            "\nproperties order (in place): zulu → alpha → mike\n\
             required-hoisted:            zulu → mike → alpha\n"
        );
    }

    /// `Option<T>` has a list for a `type`: still an object to close. (Not
    /// inlined it is a `$ref` beside a `null`.)
    #[cfg(feature = "schema-inline")]
    #[test]
    fn sanitize_closes_an_optional_empty_struct() {
        #[derive(schemars::JsonSchema)]
        struct Empty {}
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Outer {
            empty: Option<Empty>,
            text: Option<String>,
        }

        let schema = schema_for::<Outer>();
        let property = |name: &str| &schema["properties"][name];
        assert_eq!(property("empty")["additionalProperties"], false);
        assert_eq!(property("text").get("additionalProperties"), None);
    }

    #[derive(Serialize, schemars::JsonSchema)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum Shape {
        Dot { x: i32 },
        Name { y: String },
    }

    #[derive(Serialize, schemars::JsonSchema)]
    struct Drawn<T> {
        note: Option<String>,
        s: String,
        #[serde(flatten)]
        shape: T,
    }

    /// Whether `value` fits a sanitized `schema`, by the keywords these tests
    /// have in theirs.
    fn fits(schema: &serde_json::Value, value: &serde_json::Value) -> bool {
        let Some(map) = value.as_object() else {
            let kinds = &schema["type"];
            let kind = match value {
                serde_json::Value::Null => "null",
                serde_json::Value::String(_) => "string",
                _ => "integer",
            };
            return (*kinds == kind
                || kinds.as_array().is_some_and(|k| k.contains(&json!(kind))))
                && schema.get("const").is_none_or(|only| only == value);
        };
        let required = schema["required"].as_array();
        let closed = schema.get("additionalProperties") == Some(&json!(false));
        required
            .into_iter()
            .flatten()
            .all(|key| map.contains_key(key.as_str().unwrap()))
            && map.iter().all(|(key, value)| {
                match schema["properties"].get(key) {
                    Some(schema) => fits(schema, value),
                    None => !closed,
                }
            })
            && schema["allOf"]
                .as_array()
                .is_none_or(|all| all.iter().all(|part| fits(part, value)))
            && ["anyOf", "oneOf"].iter().all(|of| {
                schema.get(of).is_none_or(|branches| {
                    branches.as_array().unwrap().iter().any(|b| fits(b, value))
                })
            })
    }

    /// A flattened enum's branches describe the object its struct does, so
    /// closing both would leave nothing that fits.
    #[test]
    fn sanitize_keeps_a_flattened_enum_satisfiable() {
        let shapes = || [Shape::Dot { x: 1 }, Shape::Name { y: "n".into() }];
        fn value<T: Serialize>(shape: T) -> serde_json::Value {
            serde_json::to_value(Drawn {
                note: None,
                s: "s".into(),
                shape,
            })
            .unwrap()
        }

        let schema = schema_for::<Drawn<Shape>>();
        for shape in shapes() {
            assert!(fits(&schema, &value(shape)), "{schema:#}");
        }
        // Closed still, and still in need of what each part requires.
        for refused in [
            json!({"s": "s", "kind": "dot", "x": 1, "more": 1}),
            json!({"s": "s", "kind": "dot"}),
            json!({"kind": "dot", "x": 1}),
            json!({"s": "s"}),
        ] {
            assert!(!fits(&schema, &refused), "{refused}: {schema:#}");
        }
        // Applying it again changes nothing.
        let mut again = schema.clone();
        sanitize_for_anthropic(&mut again);
        assert_eq!(again, schema);

        // An optional one, one in another, and two in one.
        let optional = schema_for::<Drawn<Option<Shape>>>();
        for shape in shapes() {
            assert!(fits(&optional, &value(Some(shape))), "{optional:#}");
        }
        assert!(fits(&optional, &json!({"s": "s"})), "{optional:#}");

        #[derive(Serialize, schemars::JsonSchema)]
        #[serde(untagged)]
        enum Size {
            Wide { width: i32 },
            High { height: i32 },
        }
        #[derive(Serialize, schemars::JsonSchema)]
        struct Both {
            #[serde(flatten)]
            size: Size,
            #[serde(flatten)]
            shape: Shape,
        }
        let both = schema_for::<Drawn<Both>>();
        for size in [Size::Wide { width: 1 }, Size::High { height: 2 }] {
            let fit = value(Both {
                size,
                shape: Shape::Dot { x: 1 },
            });
            assert!(fits(&both, &fit), "{both:#}");
        }
        let unshaped = json!({"s": "s", "width": 1});
        assert!(!fits(&both, &unshaped), "{both:#}");
    }

    /// The bug: two of them are an `allOf` of unions, each closed on its own,
    /// so nothing fitted both.
    #[test]
    fn sanitize_keeps_two_flattened_enums_satisfiable() {
        #[derive(Serialize, schemars::JsonSchema)]
        #[serde(tag = "fill", rename_all = "snake_case")]
        enum Fill {
            Plain { color: String },
            Empty,
        }
        #[derive(Serialize, schemars::JsonSchema)]
        struct Filled {
            s: String,
            #[serde(flatten)]
            shape: Shape,
            #[serde(flatten)]
            fill: Fill,
        }

        let schema = schema_for::<Filled>();
        for shape in [json!({"x": 1}), json!({"y": "n"})] {
            for fill in [json!({"color": "red"}), json!({})] {
                let kind = if shape["x"] == 1 { "dot" } else { "name" };
                let name = if fill["color"] == "red" {
                    "plain"
                } else {
                    "empty"
                };
                let mut value = json!({"s": "s", "kind": kind, "fill": name});
                for part in [&shape, &fill] {
                    let part = part.as_object().unwrap().clone();
                    value.as_object_mut().unwrap().extend(part);
                }
                assert!(fits(&schema, &value), "{value}: {schema:#}");
                value["more"] = json!(1);
                assert!(!fits(&schema, &value), "{value}: {schema:#}");
            }
        }
        // And what serde makes of it.
        let color = "red".into();
        for fill in [Fill::Plain { color }, Fill::Empty] {
            let value = serde_json::to_value(Filled {
                s: "s".into(),
                shape: Shape::Name { y: "n".into() },
                fill,
            });
            assert!(fits(&schema, &value.unwrap()), "{schema:#}");
        }
        assert!(!fits(&schema, &json!({"s": "s", "kind": "dot", "x": 1})));
        // The API takes no union beside another keyword, or in an `allOf`.
        assert_eq!(schema["anyOf"].as_array().unwrap().len(), 4);
        for keyword in ["allOf", "oneOf", "type", "properties"] {
            assert!(schema.get(keyword).is_none(), "{keyword}: {schema:#}");
        }

        let mut again = schema.clone();
        sanitize_for_anthropic(&mut again);
        assert_eq!(again, schema);
    }

    /// Objects in an `allOf` are one object, as the unions are.
    #[test]
    fn sanitize_merges_the_objects_of_an_all_of() {
        let part = |name: &str| {
            let properties: serde_json::Map<_, _> =
                [(name.to_owned(), json!({"type": "string"}))]
                    .into_iter()
                    .collect();
            json!({
                "type": "object",
                "properties": properties,
                "required": [name],
            })
        };
        let mut schema = json!({"title": "T", "allOf": [part("a"), part("b")]});
        sanitize_for_anthropic(&mut schema);
        assert_eq!(
            schema,
            json!({
                "title": "T",
                "type": "object",
                "properties": {
                    "a": {"type": "string"}, "b": {"type": "string"},
                },
                "required": ["a", "b"],
                "additionalProperties": false,
            })
        );
    }

    /// Branches that only narrow the object beside them are left alone.
    #[test]
    fn sanitize_leaves_narrowing_branches() {
        let mut schema = json!({
            "type": "object",
            "properties": {"a": {"type": "string"}, "b": {"type": "string"}},
            "anyOf": [{"required": ["a"]}, {"required": ["b"]}],
        });
        let mut closed = schema.clone();
        closed["additionalProperties"] = false.into();
        sanitize_for_anthropic(&mut schema);
        assert_eq!(schema, closed);
    }
}
