//! Typed tools: a layer over the object-safe [`Tool`] trait that lets an
//! author declare an `Args` struct per [`Method`] and have the schema derived
//! and the [`Use::input`] deserialized automatically.
//!
//! The pieces:
//! - [`ToolArgs`] — a deserializable, schema-bearing argument struct.
//! - [`Method`] — one typed handler over shared tool state `S`.
//! - [`ErasedMethod`] — object-safe erasure so methods with heterogeneous
//!   `Args` coexist in one `Vec`; blanket-implemented for every [`Method`].
//! - [`Methods`] — the author-facing trait: a tool's [`Method`] set plus the
//!   lifecycle/state hooks mirrored from [`Tool`].
//! - [`Typed`] — newtype adapter that bridges a hand-written [`Methods`] to
//!   [`Tool`] so it can live in a [`ToolBox`](super::ToolBox).
//!
//! A blanket `impl<T: Methods> Tool for T` is impossible — Rust coherence
//! would conflict it with [`ToolBox`](super::ToolBox)'s own `impl Tool` (no
//! negative reasoning). So the [`tool`](macro@crate::tool::tool) macro instead
//! emits a *concrete* `impl Tool for YourTool` (no wrapper needed), and
//! [`Typed`] covers the hand-written-[`Methods`] case as a distinct type. Both
//! reuse [`dispatch_methods`]/[`methods_definitions`].
//!
//! [`Tool`]: super::Tool
//! [`Use::input`]: super::Use::input
use crate::{
    Prompt,
    prompt::message::Content,
    tool::{self, CustomMethodDef, Tool, ToolBox, Use},
};

/// A deserializable argument struct for a [`Method`]. The schema is derived
/// from `Self` via [`schemars`] and sanitized to Anthropic's accepted subset.
pub trait ToolArgs:
    serde::de::DeserializeOwned + schemars::JsonSchema + Send + Sync + 'static
{
    /// Method name, unique within its tool. [`Typed`] routes by matching this
    /// as a suffix of the (possibly namespaced) called name: the longest that
    /// matches is called. The API takes ASCII letters, digits, `_` and `-`, and
    /// at most 128 of them with the [namespace](ToolBox::SEP).
    const NAME: &'static str;
    /// Method description shown to the model. Not empty:
    /// [`definition`](Self::definition) panics if it is.
    const DESCRIPTION: &'static str;
    /// When `true`, the generated [`CustomMethodDef`] is marked
    /// [`defer_loading`](CustomMethodDef::defer_loading) so the API loads its schema
    /// only when the model discovers it through the [tool-search
    /// tool](crate::tool::ServerMethodDef::tool_search_regex). Defaults to `false`.
    /// Set it with `#[tool(defer_loading)]` on a `#[derive(ToolArgs)]` type or
    /// `#[method(defer_loading)]` in a `#[tool]` impl, or flip a whole
    /// toolset at assembly time with [`Prompt::defer_tools`].
    ///
    /// [`Prompt::defer_tools`]: crate::Prompt::defer_tools
    const DEFER_LOADING: bool = false;

    /// The generated [`CustomMethodDef`]'s
    /// [`eager_input_streaming`](CustomMethodDef::eager_input_streaming):
    /// with `Some(true)`, a streamed call's input arrives as it is
    /// generated. Defaults to `None`, which leaves the choice to the API. Set
    /// it with `#[tool(eager_input_streaming)]` on a `#[derive(ToolArgs)]`
    /// type or `#[method(eager_input_streaming)]`; `= false` sends `false`.
    const EAGER_INPUT_STREAMING: Option<bool> = None;

    /// Contexts this method may be invoked from — the generated
    /// [`CustomMethodDef`]'s [`allowed_callers`](CustomMethodDef::allowed_callers). Empty
    /// (the default) omits the field, i.e. the API's `["direct"]`. Set it with
    /// `#[method(allowed_callers(code_execution_20260120))]` in a `#[tool]`
    /// impl, or the same in `#[tool(…)]` on a `#[derive(ToolArgs)]` type, to
    /// opt the method into [programmatic tool calling].
    ///
    /// [programmatic tool calling]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>
    const ALLOWED_CALLERS: &'static [crate::tool::AllowedCaller] = &[];

    /// When `true`, the generated [`CustomMethodDef`] is marked
    /// [`strict`](CustomMethodDef::strict), enabling [strict tool use] — the
    /// API validates arguments against the schema exactly and the constrained
    /// decoder emits fields in `properties` (declaration) order, so an args
    /// struct that declares its reasoning field first is guaranteed to reason
    /// before it commits. Defaults to `false`. Set it on a `#[tool]` impl with
    /// `#[tool(strict)]` (every method) or `#[method(strict)]` (one method),
    /// or on a `#[derive(ToolArgs)]` type with `#[tool(strict)]`.
    ///
    /// Not compatible with [`ALLOWED_CALLERS`](Self::ALLOWED_CALLERS)
    /// (programmatic tool calling) — the API rejects that combination.
    ///
    /// [strict tool use]: <https://docs.anthropic.com/en/docs/agents-and-tools/tool-use/strict-tool-use>
    const STRICT: bool = false;

    /// Read `Self` from a call's [`Use::input`], or say why not in words the
    /// model can correct itself by, naming the offending field.
    fn from_input(
        input: serde_json::Value,
    ) -> std::result::Result<Self, Content> {
        // `serde_path_to_error` augments the message with the path to the
        // offending field.
        serde_path_to_error::deserialize(input).map_err(|err| {
            let path = err.path().to_string();
            let message = err.into_inner().to_string();
            if path.is_empty() {
                format!("Invalid arguments: {message}").into()
            } else {
                format!("Invalid arguments at `{path}`: {message}").into()
            }
        })
    }

    /// JSON Schema for `Self`, with subschemas inlined (by the default
    /// `schema-inline` feature) and sanitized for Anthropic. See
    /// [`schema_for`](crate::prompt::output::schema_for) — which explains why
    /// inlining matters under [`STRICT`](Self::STRICT) — and
    /// [`sanitize_for_anthropic`](crate::prompt::output::sanitize_for_anthropic)
    /// for the keyword rules.
    fn schema() -> serde_json::Value {
        crate::prompt::output::schema_for::<Self>()
    }

    /// The wire [`CustomMethodDef`] assembled from [`NAME`](Self::NAME),
    /// [`DESCRIPTION`](Self::DESCRIPTION), and [`schema`](Self::schema).
    ///
    /// With the `log` feature, warns when [`STRICT`](Self::STRICT) is set and
    /// a `$ref` survives into the schema — a recursive type, or the
    /// `schema-inline` feature turned off. Anthropic's strict grammar
    /// compiler mis-decodes those silently; see
    /// [`schema_for`](crate::prompt::output::schema_for).
    ///
    /// # Panics
    ///
    /// If [`MethodBuilder::build`](crate::tool::MethodBuilder::build) rejects
    /// it: when [`DESCRIPTION`](Self::DESCRIPTION) is empty, as for a method
    /// or struct with no doc comment, or [`NAME`](Self::NAME) is; and with
    /// `schema-order-check` (default), when `Self` declares a required field
    /// after an optional one.
    fn definition() -> CustomMethodDef {
        let schema = Self::schema();

        #[cfg(feature = "log")]
        if Self::STRICT && crate::prompt::output::contains_ref(&schema) {
            log::warn!(
                "tool {name:?} sets strict but its schema still contains a \
                 $ref. Anthropic's strict grammar compiler mis-decodes $ref \
                 subschemas, silently emitting values the model did not \
                 choose (~20-40% on a small enum). Either the type is \
                 recursive (which cannot be inlined, and which Anthropic \
                 rejects outright when the cycle runs through $defs) or the \
                 `schema-inline` feature is off. See \
                 https://github.com/claudeopusagora/anthropic-strict-ref-repro",
                name = Self::NAME,
            );
        }

        let mut def = CustomMethodDef::builder(Self::NAME)
            .description(Self::DESCRIPTION)
            .schema(schema)
            // No `build_unchecked` hint: the fix is reordering `Self`'s fields.
            .build_checked("")
            // Nothing at run time decides this, only how `Self` is declared.
            .unwrap_or_else(|err| {
                panic!("tool method `{}`: {err}", Self::NAME)
            });
        def.defer_loading = Self::DEFER_LOADING.then_some(true);
        def.eager_input_streaming = Self::EAGER_INPUT_STREAMING;
        def.strict = Self::STRICT.then_some(true);
        def.allowed_callers = (!Self::ALLOWED_CALLERS.is_empty())
            .then(|| Self::ALLOWED_CALLERS.to_vec());
        def
    }
}

/// One typed method over shared tool state `S`. Implement (or derive) this per
/// method; the body receives already-deserialized [`Args`](Self::Args).
///
/// Return `Ok` with the [`Content`] (`.into()` makes it from a `&str`,
/// `String`, image [`Block`](crate::prompt::message::Block), …) for success, or
/// `Err` for an error result — [`Typed`] attaches the `tool_use_id` and marks
/// the error.
#[async_trait::async_trait]
pub trait Method<S: Send>: Send + Sync {
    /// The arguments this method takes.
    type Args: ToolArgs;

    /// Run the method against shared `state` with deserialized `args`.
    async fn run(
        &self,
        state: &mut S,
        args: Self::Args,
    ) -> std::result::Result<Content, Content>;
}

/// Object-safe erasure of a [`Method`] so methods with different
/// [`Args`](Method::Args) types share one `Vec<Box<dyn ErasedMethod<S>>>`.
/// Blanket-implemented for every [`Method`]. Implement it directly only for a
/// method that needs the [`Use`] itself, as `#[tool]` does for one with a
/// `#[call_id]` parameter.
#[async_trait::async_trait]
pub trait ErasedMethod<S>: Send + Sync {
    /// Method name (cheap; for routing). See [`ToolArgs::NAME`].
    fn name(&self) -> &'static str;
    /// The wire [`CustomMethodDef`] (builds the schema). See [`ToolArgs::definition`].
    fn definition(&self) -> CustomMethodDef;
    /// Read the method's `Args` from the `call` (see
    /// [`ToolArgs::from_input`]) and run it. `Err` is an error result.
    async fn dispatch(
        &self,
        state: &mut S,
        call: Use,
    ) -> std::result::Result<Content, Content>;
}

#[async_trait::async_trait]
impl<S: Send, M: Method<S>> ErasedMethod<S> for M {
    fn name(&self) -> &'static str {
        <M::Args as ToolArgs>::NAME
    }

    fn definition(&self) -> CustomMethodDef {
        <M::Args as ToolArgs>::definition()
    }

    async fn dispatch(
        &self,
        state: &mut S,
        call: Use,
    ) -> std::result::Result<Content, Content> {
        self.run(state, M::Args::from_input(call.input)?).await
    }
}

/// The author-facing typed tool: a [`Method`] set plus the lifecycle/state
/// hooks mirrored from [`Tool`]. Wrap in [`Typed`] to use as a [`Tool`].
#[async_trait::async_trait]
pub trait Methods: Send + Sized {
    /// Tool name.
    const NAME: &'static str;

    /// When `true`, method names go on the wire **bare** — no `tool__` segment
    /// (see [`methods_definitions`]). [`NAME`](Self::NAME) still names the tool
    /// itself (registry key, mailbox source). Set with `#[tool(flat)]`. Pair
    /// with [`ToolBox::flat`](super::ToolBox::flat) to drop the box segment
    /// too. Suffix routing makes dispatch indifferent to the choice.
    const FLAT: bool = false;

    /// The methods this tool provides, erased so heterogeneous `Args` coexist.
    fn methods(&self) -> Vec<Box<dyn ErasedMethod<Self>>>;

    /// See [`Tool::save_json`].
    async fn save_json(&mut self) -> serde_json::Value {
        serde_json::Value::Null
    }
    /// See [`Tool::load_json`].
    async fn load_json(
        &mut self,
        _json: serde_json::Value,
    ) -> std::result::Result<(), String> {
        Ok(())
    }
    /// See [`Tool::on_init`].
    async fn on_init(
        &mut self,
        _prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }
    /// See [`Tool::on_turn`].
    async fn on_turn(
        &mut self,
        _prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }
    /// See [`Tool::on_teardown`].
    async fn on_teardown(
        &mut self,
        _prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }
}

/// Namespace each of `tool`'s methods as `tool__method` for the wire, so
/// distinct tools sharing a bare method name (e.g. two `push`es) don't collide
/// in a [`ToolBox`](super::ToolBox), which further prefixes its own name
/// (`box__tool__method`). A [`FLAT`](Methods::FLAT) tool skips its segment.
/// Shared by [`Typed`] and the `#[tool]`-generated `impl Tool`.
#[doc(hidden)]
pub fn methods_definitions<M: Methods>(tool: &M) -> Vec<tool::MethodDef> {
    tool.methods()
        .iter()
        .map(|m| {
            let mut def = m.definition();
            if !M::FLAT {
                def.name =
                    format!("{}{}{}", M::NAME, ToolBox::SEP, def.name).into();
            }
            tool::MethodDef::Custom(def)
        })
        .collect()
}

/// Route a [`Use`] to the matching [`Method`] of `tool` and dispatch it. The
/// shared body of [`Tool::call`] for [`Typed`] and `#[tool]`-generated tools.
#[doc(hidden)]
pub async fn dispatch_methods<M: Methods + Send>(
    tool: &mut M,
    call: Use,
) -> tool::Result {
    let handlers = tool.methods();
    // `call.name` is the fully-qualified (`box__tool__method`) name, or a part
    // of it. A method's own name can have a `SEP` in it, or start with half of
    // one, so the name isn't split: the longest that ends it, after a `SEP`,
    // is meant. This tool's name before it settles it.
    let named = |prefix: &str, method: &str| {
        call.name.strip_suffix(method).is_some_and(|before| {
            before.strip_suffix(prefix).is_some_and(|before| {
                before.is_empty() || before.ends_with(ToolBox::SEP)
            })
        })
    };
    let own = format!("{}{}", M::NAME, ToolBox::SEP);
    let target = handlers
        .iter()
        .filter(|m| named("", m.name()))
        .max_by_key(|m| (named(&own, m.name()), m.name().len()));
    match target {
        Some(method) => {
            // `dispatch` takes the call: what answers it is filled in after.
            let mut result = call.result(Content(Vec::new()));
            let outcome = method.dispatch(tool, call).await;
            let failed = outcome.is_err();
            result.content = outcome.unwrap_or_else(|content| content);
            if failed { result.error() } else { result }
        }
        None => call
            .result(format!(
                "Method `{}` not found on `{}`.",
                call.name,
                M::NAME
            ))
            .error(),
    }
}

/// Newtype adapter bridging a **hand-written** [`Methods`] tool to the
/// object-safe [`Tool`] trait. Add to a [`ToolBox`](super::ToolBox) with
/// [`ToolBox::add_typed`](super::ToolBox::add_typed).
///
/// Tools written with the [`tool`](macro@crate::tool::tool) macro get a
/// concrete `impl Tool` directly and need no wrapper — use them as-is.
pub struct Typed<T>(pub T);

#[async_trait::async_trait]
impl<T: Methods + Send> Tool for Typed<T> {
    fn name(&self) -> &str {
        T::NAME
    }

    fn definitions(&self) -> Vec<tool::MethodDef> {
        methods_definitions(&self.0)
    }

    async fn call(&mut self, call: Use) -> tool::Result {
        dispatch_methods(&mut self.0, call).await
    }

    async fn save_json(&mut self) -> serde_json::Value {
        self.0.save_json().await
    }

    async fn load_json(
        &mut self,
        json: serde_json::Value,
    ) -> std::result::Result<(), String> {
        self.0.load_json(json).await
    }

    async fn on_init(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.0.on_init(prompt).await
    }

    async fn on_turn(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.0.on_turn(prompt).await
    }

    async fn on_teardown(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.0.on_teardown(prompt).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize, schemars::JsonSchema)]
    struct Push {
        note: String,
    }
    impl ToolArgs for Push {
        const NAME: &'static str = "push";
        const DESCRIPTION: &'static str = "Append a note.";
    }

    // A no-arg method: proves the relaxed `build()` accepts an empty-property
    // schema and that heterogeneous `Args` coexist.
    #[derive(Deserialize, schemars::JsonSchema)]
    struct Clear {}
    impl ToolArgs for Clear {
        const NAME: &'static str = "clear";
        const DESCRIPTION: &'static str = "Clear all notes.";
    }

    #[derive(Default)]
    struct Notes {
        notes: Vec<String>,
    }

    struct PushMethod;
    #[async_trait::async_trait]
    impl Method<Notes> for PushMethod {
        type Args = Push;
        async fn run(
            &self,
            state: &mut Notes,
            args: Push,
        ) -> std::result::Result<Content, Content> {
            state.notes.push(args.note);
            Ok("noted".into())
        }
    }

    struct ClearMethod;
    #[async_trait::async_trait]
    impl Method<Notes> for ClearMethod {
        type Args = Clear;
        async fn run(
            &self,
            state: &mut Notes,
            _args: Clear,
        ) -> std::result::Result<Content, Content> {
            state.notes.clear();
            Ok("cleared".into())
        }
    }

    impl Methods for Notes {
        const NAME: &'static str = "notes";
        fn methods(&self) -> Vec<Box<dyn ErasedMethod<Self>>> {
            vec![
                Box::new(PushMethod) as Box<dyn ErasedMethod<Self>>,
                Box::new(ClearMethod),
            ]
        }
    }

    fn call_with(name: &str, input: serde_json::Value) -> Use {
        Use::new(name.to_string(), input).with_id("id")
    }

    #[tokio::test]
    async fn dispatches_heterogeneous_methods() {
        let mut tool = Typed(Notes::default());

        let r = tool
            .call(call_with("push", serde_json::json!({"note": "hi"})))
            .await;
        assert!(!r.is_error(), "{}", r.content);
        assert_eq!(tool.0.notes, vec!["hi".to_string()]);

        // Namespaced suffix routing for the no-arg method.
        let r = tool
            .call(call_with("notes__clear", serde_json::json!({})))
            .await;
        assert!(!r.is_error(), "{}", r.content);
        assert!(tool.0.notes.is_empty());
    }

    #[tokio::test]
    async fn arg_validation_error_carries_path() {
        let mut tool = Typed(Notes::default());
        let r = tool
            .call(call_with("push", serde_json::json!({"note": 123})))
            .await;
        assert!(r.is_error());
        let msg = r.content.to_string();
        assert!(msg.contains("Invalid arguments"), "got: {msg}");
        assert!(msg.contains("note"), "path should name the field: {msg}");
    }

    #[tokio::test]
    async fn unknown_method_is_error() {
        let mut tool = Typed(Notes::default());
        let r = tool.call(call_with("nope", serde_json::json!({}))).await;
        assert!(r.is_error());
    }

    #[test]
    fn no_arg_definition_builds() {
        let def = <Clear as ToolArgs>::definition();
        assert_eq!(def.name, "clear");
        assert_eq!(def.schema["type"], "object");
    }

    // A `ToolArgs` whose `DEFER_LOADING` is overridden to `true`.
    #[derive(Deserialize, schemars::JsonSchema)]
    struct Deferred {}
    impl ToolArgs for Deferred {
        const NAME: &'static str = "deferred";
        const DESCRIPTION: &'static str = "A deferred method.";
        const DEFER_LOADING: bool = true;
    }

    #[test]
    fn defer_loading_const_flows_into_definition() {
        // Default is `false`, so the field elides.
        assert_eq!(<Clear as ToolArgs>::definition().defer_loading, None);
        // Overridden to `true`, so it is carried onto the `CustomMethodDef`.
        assert_eq!(
            <Deferred as ToolArgs>::definition().defer_loading,
            Some(true)
        );
    }

    // A `ToolArgs` whose `STRICT` is overridden to `true`.
    #[derive(Deserialize, schemars::JsonSchema)]
    struct Strict {}
    impl ToolArgs for Strict {
        const NAME: &'static str = "strict";
        const DESCRIPTION: &'static str = "A strict method.";
        const STRICT: bool = true;
    }

    #[test]
    fn strict_const_flows_into_definition() {
        // Default is `false`, so the field elides.
        assert_eq!(<Clear as ToolArgs>::definition().strict, None);
        // Overridden to `true`, so it is carried onto the `CustomMethodDef`.
        assert_eq!(<Strict as ToolArgs>::definition().strict, Some(true));
    }

    #[test]
    fn definitions_are_namespaced_by_tool() {
        let names: Vec<_> = Typed(Notes::default())
            .definitions()
            .into_iter()
            .map(|d| d.name().to_string())
            .collect();
        assert!(names.contains(&"notes__push".to_string()));
        assert!(names.contains(&"notes__clear".to_string()));
    }

    // A hand-written `Methods` with `FLAT = true` — the non-macro flat path.
    #[derive(Default)]
    struct BareNotes {
        notes: Vec<String>,
    }

    struct BarePush;
    #[async_trait::async_trait]
    impl Method<BareNotes> for BarePush {
        type Args = Push;
        async fn run(
            &self,
            state: &mut BareNotes,
            args: Push,
        ) -> std::result::Result<Content, Content> {
            state.notes.push(args.note);
            Ok("noted".into())
        }
    }

    impl Methods for BareNotes {
        const NAME: &'static str = "bare_notes";
        const FLAT: bool = true;
        fn methods(&self) -> Vec<Box<dyn ErasedMethod<Self>>> {
            vec![Box::new(BarePush) as Box<dyn ErasedMethod<Self>>]
        }
    }

    #[tokio::test]
    async fn flat_definitions_skip_the_tool_segment() {
        let mut tool = Typed(BareNotes::default());
        let names: Vec<_> = tool
            .definitions()
            .into_iter()
            .map(|d| d.name().to_string())
            .collect();
        assert_eq!(names, vec!["push".to_string()]);

        // Bare-name dispatch (suffix routing degenerates to the whole name).
        let r = tool
            .call(call_with("push", serde_json::json!({"note": "hi"})))
            .await;
        assert!(!r.is_error(), "{}", r.content);
        assert_eq!(tool.0.notes, vec!["hi".to_string()]);
    }

    /// [`ToolArgs::schema`] calls `sanitize_for_anthropic` on its own, so it
    /// needs order coverage independent of `OutputConfig::for_type` — a
    /// regression could land here without touching `output.rs`.
    ///
    /// This matters more for tools than for structured output: Anthropic's
    /// constrained decoder follows `properties` order under `strict`, so a
    /// tool whose args are ordered to put reasoning before the commitment
    /// would otherwise have that order enforced backwards.
    #[test]
    #[cfg(feature = "schema-order")]
    fn tool_args_schema_preserves_declaration_order() {
        // Strictly reverse-alphabetical: a regression to the sorted backend
        // yields the exact reverse.
        #[derive(Deserialize, schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Reversed {
            zulu: String,
            yankee: u32,
            xray: bool,
        }
        impl ToolArgs for Reversed {
            const NAME: &'static str = "reversed";
            const DESCRIPTION: &'static str = "Order probe.";
        }

        fn assert_order(json: &str) {
            let offsets: Vec<usize> = ["zulu", "yankee", "xray"]
                .iter()
                .map(|k| {
                    json.find(&format!("\"{k}\":"))
                        .unwrap_or_else(|| panic!("{k} missing in {json}"))
                })
                .collect();
            assert!(
                offsets.windows(2).all(|w| w[0] < w[1]),
                "declaration order lost: offsets {offsets:?} in {json}"
            );
        }

        assert_order(&serde_json::to_string(&Reversed::schema()).unwrap());
        // And through the full definition — that is what actually ships in
        // `Prompt::tools`.
        assert_order(&serde_json::to_string(&Reversed::definition()).unwrap());
    }
}
