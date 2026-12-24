//! Integration tests for `#[derive(ToolArgs)]`.
//!
//! Lives here (not in `misanthropic-derive`) so it exercises the real
//! re-exports through `misanthropic` without a dev-dependency cycle. The
//! single `use` below brings in both the trait and the derive macro (same
//! path, different namespaces) — the serde `Serialize` pattern.
#![cfg(feature = "derive")]

use misanthropic::tool::ToolArgs;

/// Append a note.
#[derive(serde::Deserialize, schemars::JsonSchema, ToolArgs)]
#[allow(dead_code)]
struct Push {
    note: String,
}

/// This doc comment is overridden by the attribute below.
#[derive(serde::Deserialize, schemars::JsonSchema, ToolArgs)]
#[tool(name = "clear_all", description = "Erase everything.")]
struct Clear {}

/// A deferred, eagerly streamed tool: `#[tool(defer_loading)]` flips
/// [`ToolArgs::DEFER_LOADING`], and `eager_input_streaming`
/// [`ToolArgs::EAGER_INPUT_STREAMING`].
#[derive(serde::Deserialize, schemars::JsonSchema, ToolArgs)]
#[allow(dead_code)]
#[tool(defer_loading, eager_input_streaming)]
struct Lookup {
    query: String,
}

/// Opts out of eager streaming in so many words.
#[derive(serde::Deserialize, schemars::JsonSchema, ToolArgs)]
#[tool(eager_input_streaming = false)]
struct Buffered {}

/// A strict tool: `#[tool(strict)]` flips [`ToolArgs::STRICT`].
#[derive(serde::Deserialize, schemars::JsonSchema, ToolArgs)]
#[allow(dead_code)]
#[tool(strict)]
struct Commit {
    reasoning: String,
    decision: String,
}

#[test]
fn name_defaults_to_ident_and_description_from_doc() {
    assert_eq!(<Push as ToolArgs>::NAME, "Push");
    assert_eq!(<Push as ToolArgs>::DESCRIPTION, "Append a note.");
}

#[test]
fn attributes_override_name_and_description() {
    assert_eq!(<Clear as ToolArgs>::NAME, "clear_all");
    assert_eq!(<Clear as ToolArgs>::DESCRIPTION, "Erase everything.");
}

#[test]
// The `assert!`s below deliberately pin the value of a compile-time associated
// const (`DEFER_LOADING`) as a regression guard — that's the point of the test,
// not a mistake clippy should flatten.
#[allow(clippy::assertions_on_constants)]
fn defer_loading_defaults_false_and_is_overridable() {
    // Default: the const is `false` and the field elides on the wire.
    assert!(!<Push as ToolArgs>::DEFER_LOADING);
    assert_eq!(<Push as ToolArgs>::definition().defer_loading, None);
    // `#[tool(defer_loading)]` flips it and carries onto the `CustomMethodDef`.
    assert!(<Lookup as ToolArgs>::DEFER_LOADING);
    assert_eq!(<Lookup as ToolArgs>::definition().defer_loading, Some(true));
}

#[test]
fn eager_input_streaming_is_overridable() {
    assert_eq!(<Push as ToolArgs>::definition().eager_input_streaming, None);
    assert_eq!(
        <Lookup as ToolArgs>::definition().eager_input_streaming,
        Some(true)
    );
    // `= false` is sent, not dropped.
    let buffered = <Buffered as ToolArgs>::definition();
    let wire = serde_json::to_value(buffered).unwrap();
    assert_eq!(wire["eager_input_streaming"], false);
}

#[test]
// Pins compile-time consts as a regression guard, same as the
// `defer_loading` test above.
#[allow(clippy::assertions_on_constants)]
fn strict_defaults_false_and_is_overridable() {
    // Default: the const is `false` and the field elides on the wire.
    assert!(!<Push as ToolArgs>::STRICT);
    assert_eq!(<Push as ToolArgs>::definition().strict, None);
    // `#[tool(strict)]` flips it and carries onto the `CustomMethodDef`.
    assert!(<Commit as ToolArgs>::STRICT);
    assert_eq!(<Commit as ToolArgs>::definition().strict, Some(true));
}

#[test]
fn definition_builds_from_derived_consts() {
    let def = <Push as ToolArgs>::definition();
    assert_eq!(def.name, "Push");
    assert_eq!(def.description, "Append a note.");
    assert_eq!(def.schema["type"], "object");
    assert_eq!(def.schema["properties"]["note"]["type"], "string");
}

/// The derive's actual purpose: a **hand-written** [`Method`] whose `Args` use
/// `#[derive(ToolArgs)]` instead of a hand-written `impl ToolArgs`. This is the
/// path `#[tool]` automates; here we drive it manually and dispatch through
/// [`Typed`] to prove the derive wires up end-to-end.
mod hand_written_method {
    use misanthropic::{
        prompt::message::Content,
        tool::{ErasedMethod, Method, Methods, Tool, ToolArgs, Typed, Use},
    };

    /// Greet someone by name.
    #[derive(serde::Deserialize, schemars::JsonSchema, ToolArgs)]
    #[tool(name = "greet")]
    struct Greet {
        name: String,
    }

    struct Greeter;

    struct GreetMethod;

    #[async_trait::async_trait]
    impl Method<Greeter> for GreetMethod {
        type Args = Greet;
        async fn run(
            &self,
            _state: &mut Greeter,
            args: Greet,
        ) -> Result<Content, Content> {
            Ok(format!("Hello, {}!", args.name).into())
        }
    }

    impl Methods for Greeter {
        const NAME: &'static str = "Greeter";
        fn methods(&self) -> Vec<Box<dyn ErasedMethod<Self>>> {
            vec![Box::new(GreetMethod)]
        }
    }

    #[test]
    fn derived_args_carry_name_and_doc() {
        assert_eq!(<Greet as ToolArgs>::NAME, "greet");
        assert_eq!(<Greet as ToolArgs>::DESCRIPTION, "Greet someone by name.");
    }

    #[tokio::test]
    async fn derived_args_drive_a_hand_written_method() {
        let mut greeter = Typed(Greeter);
        let result = greeter
            .call(
                Use::new(
                    "Greeter__greet",
                    serde_json::json!({ "name": "world" }),
                )
                .with_id("id"),
            )
            .await;
        assert!(!result.is_error(), "{}", result.content);
        assert_eq!(result.content.to_string(), "Hello, world!");
    }
}

/// The compile-time `schema-order-check` and the runtime one in
/// `MethodBuilder::build` agree on what's required: `#[schemars(required)]`
/// keeps an `Option` required, and a skipped field leaves the schema.
#[cfg(feature = "schema-order-check")]
mod schema_order {
    use misanthropic::tool::ToolArgs;

    /// Required first, then optional.
    #[derive(serde::Deserialize, schemars::JsonSchema, ToolArgs)]
    #[allow(dead_code)]
    struct Grouped {
        #[schemars(required)]
        title: Option<String>,
        body: String,
        #[serde(skip)]
        cache: u32,
        note: Option<String>,
        #[serde(default)]
        count: u32,
    }

    #[test]
    fn grouped_fields_build_in_declaration_order() {
        let def = Grouped::definition();
        let properties: Vec<_> = def.schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(properties, ["title", "body", "note", "count"]);
        assert_eq!(
            def.schema["required"],
            serde_json::Value::from(["title", "body"])
        );
    }
}
