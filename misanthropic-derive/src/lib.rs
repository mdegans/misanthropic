//! Derive macros for the [`misanthropic`] typed-tool layer.
//!
//! - [`macro@ToolArgs`] — derive `misanthropic::tool::ToolArgs` on an argument
//!   struct (name from the ident, description from its doc comment).
//! - [`macro@tool`] — attribute on an `impl` block that generates the
//!   `Method`/`ToolArgs`/`Methods` wiring from `#[method]`-tagged async fns.
//!
//! These are re-exported from `misanthropic` behind its `derive` feature; use
//! them from there (`misanthropic::tool::ToolArgs`) rather than depending on
//! this crate directly. Generated code names `misanthropic` items by absolute
//! path (`::misanthropic::…`), so this crate intentionally does **not** depend
//! on `misanthropic` (which would be a cycle), but for its doc-tests.
//!
//! [`misanthropic`]: https://docs.rs/misanthropic
#![forbid(unsafe_code)]
#![warn(missing_docs)]

use proc_macro::TokenStream;

#[cfg(feature = "schema-order-check")]
mod order;
mod tool;
mod tool_args;
mod util;

/// Derive `misanthropic::tool::ToolArgs` for an argument struct.
///
/// The struct must also derive `serde::Deserialize` and `schemars::JsonSchema`
/// (the `ToolArgs` supertraits). `NAME` defaults to the struct ident and
/// `DESCRIPTION` to the struct's doc comment; override either with a
/// `#[tool(name = "…", description = "…")]` attribute. With neither a doc
/// comment nor a `description`, `ToolArgs::definition` panics.
///
/// The attribute also takes `defer_loading`, `eager_input_streaming` and
/// `strict` (bare, or `= true` / `= false`), and
/// `allowed_callers(direct, code_execution_20260120, …)`. Each sets the
/// `ToolArgs` const of that name.
///
/// With `misanthropic`'s default `schema-order-check` feature, a required
/// field declared after an optional one (`Option<…>` or serde `default`) is a
/// compile error. Required-first is the one layout every engine generates in
/// the same order, and field order changes what the model generates (an
/// explanation belongs before the decision) — subtly, and more so on smaller
/// models.
///
/// ```
/// use misanthropic::tool::ToolArgs;
///
/// /// Append a note.
/// #[derive(serde::Deserialize, schemars::JsonSchema, ToolArgs)]
/// struct Push { note: String }
///
/// assert_eq!(Push::NAME, "Push");
/// assert_eq!(Push::DESCRIPTION, "Append a note.");
/// ```
#[proc_macro_derive(ToolArgs, attributes(tool))]
pub fn derive_tool_args(input: TokenStream) -> TokenStream {
    tool_args::derive(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Generate the typed-tool wiring from an `impl` block, `impl Tool` included:
/// the type goes into a `ToolBox` as it is.
///
/// Tag each tool method `#[method]`; it must be an `async fn` taking `&mut
/// self` (or `&self`) and exactly one further argument — its `Args` type
/// (deriving `serde::Deserialize` + `schemars::JsonSchema`) — and returning
/// `Result<Content, Content>`. The macro implements `ToolArgs` for that type,
/// so each method needs one of its own, without `#[derive(ToolArgs)]`. The
/// method's name is the fn's, and its description the fn's doc comment, which
/// it must have: `ToolArgs::definition` panics without one. A method that
/// needs the id of the call it answers, say to name it when its background
/// work completes, adds a `#[call_id]` parameter: a `Cow<'static, str>`. The
/// macro keeps your fns as real inherent methods and generates a thin `Method`
/// per fn that delegates to them, plus the `Methods` impl. The tool `NAME`
/// defaults to the self type's ident; override with `#[tool(name = "…")]`. Add
/// `flat` to put method names on the wire bare — no `tool__` segment (sets
/// `Methods::FLAT`; pair with a flat `ToolBox` to drop its segment too), and
/// `strict` to make every method strict.
///
/// `#[method(…)]` takes `defer_loading`, `eager_input_streaming` and
/// `strict` (bare, or `= true` / `= false`; `strict` overrides the tool's),
/// and `allowed_callers(direct, code_execution_20260120, …)`.
///
/// Other fns of the impl can be the tool's hooks, one fn for each marker, with
/// the signature of the `Tool` method of the same name:
/// - `async`: `#[on_init]`, `#[on_turn]`, `#[on_teardown]`, `#[save_json]` and
///   `#[load_json]`;
/// - not `async`: `#[connect]` and `#[subscribe]`.
///
/// The macro can't see the `Args` fields, so with `misanthropic`'s default
/// `schema-order-check` feature a required field after an optional one isn't
/// a compile error here: `ToolArgs::definition` (and so `add_tool`) panics at
/// runtime. To catch it sooner, the macro emits one `#[cfg(test)]` test per
/// method, `__misanthropic_schema_order_{tool}_{method}` (snake-cased), that
/// fails your `cargo test`. Inside a fn body that test can't be collected:
/// `#[allow(unnameable_test_items)]` on the enclosing fn, or move the impl to
/// module level so it runs.
///
/// ```
/// use std::borrow::Cow;
/// use misanthropic::{prompt::message::Content, tool::{Tool, tool}};
///
/// #[derive(serde::Deserialize, schemars::JsonSchema)]
/// struct Push { note: String }
///
/// #[derive(serde::Deserialize, schemars::JsonSchema)]
/// struct Index {}
///
/// struct Notes(Vec<String>);
///
/// #[tool(name = "Notepad")]
/// impl Notes {
///     /// Take a note.
///     #[method]
///     async fn push(&mut self, args: Push) -> Result<Content, Content> {
///         self.0.push(args.note);
///         Ok("Noted.".into())
///     }
///
///     /// Index the notes in the background.
///     #[method]
///     async fn index(
///         &mut self,
///         _args: Index,
///         #[call_id] id: Cow<'static, str>,
///     ) -> Result<Content, Content> {
///         // Start the work here, and report it later under this `id`.
///         Ok(format!("Indexing, as {id}.").into())
///     }
/// }
///
/// assert_eq!(Notes(vec![]).definitions().len(), 2);
/// ```
#[proc_macro_attribute]
pub fn tool(attr: TokenStream, item: TokenStream) -> TokenStream {
    tool::expand(attr.into(), item.into()).into()
}
