//! `#[tool]` — generate typed-tool wiring from an `impl` block.
//!
//! The author writes their methods as ordinary inherent `async fn`s tagged
//! with marker attributes; this macro keeps those fns untouched and generates,
//! around them:
//! - one zero-sized `Method` wrapper per `#[method]` fn that **delegates** to
//!   it (`state.push(args).await`) — no body rewriting, so nothing is fragile.
//!   One with a `#[call_id]` parameter gets an `ErasedMethod` wrapper instead,
//!   which sees the whole `Use` (`state.run(args, call.id).await`);
//! - an `impl ToolArgs` for each method's `Args` type (name from the fn ident,
//!   description from its doc comment);
//! - with `schema-order-check`, a `#[cfg(test)]` test per method that builds
//!   its definition, catching required-after-optional args at `cargo test`
//!   (see `order_test`);
//! - one `impl Methods` collecting the wrappers and delegating any tagged
//!   lifecycle hooks
//!   (`#[on_init]`/`#[on_turn]`/`#[on_teardown]`/`#[save_json]`/`#[load_json]`),
//!   plus `#[connect]` / `#[subscribe]` fns spliced straight onto `impl Tool`
//!   (they're sync and not `Methods` methods).
//!
//! Generated code names everything by absolute `::misanthropic::…` path.

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{
    Attribute, FnArg, Ident, ImplItem, ImplItemFn, ItemImpl, LitStr, Signature,
    Type, ext::IdentExt, parse::Parser, spanned::Spanned,
};

use crate::util::{doc_string, parse_allowed_callers, parse_bool_flag};

/// Marker attributes recognized (and stripped) inside a `#[tool]` impl.
const MARKERS: &[&str] = &[
    "method",
    "connect",
    "subscribe",
    "on_init",
    "on_turn",
    "on_teardown",
    "save_json",
    "load_json",
];

/// Marks the parameter of a `#[method]` fn that receives its call's id.
const CALL_ID: &str = "call_id";

/// Expand `#[tool(attr)] item`.
///
/// On error we still emit the author's impl (with our markers stripped) next to
/// the `compile_error!`, so their inherent methods keep resolving and the
/// reader sees one root-cause diagnostic instead of a cascade.
pub fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    let mut item_impl: ItemImpl = match syn::parse2(item) {
        Ok(parsed) => parsed,
        // A syntactically broken impl can't be re-emitted meaningfully.
        Err(err) => return err.into_compile_error(),
    };

    let wiring = build(&item_impl, attr);
    strip_markers(&mut item_impl);

    match wiring {
        Ok(wiring) => quote! { #item_impl #wiring },
        Err(err) => {
            let err = err.into_compile_error();
            quote! { #item_impl #err }
        }
    }
}

/// Build the generated wiring (wrappers + `Methods` impl) for `item_impl`. Does
/// not mutate; [`expand`] strips markers from the re-emitted copy separately.
fn build(item_impl: &ItemImpl, attr: TokenStream) -> syn::Result<TokenStream> {
    let self_ty = (*item_impl.self_ty).clone();
    let self_ident = self_ty_ident(&self_ty)?;
    let ToolAttr {
        name,
        flat,
        strict: tool_strict,
    } = parse_tool_attr(attr)?;
    let tool_name = name.unwrap_or_else(|| self_ident.unraw().to_string());
    // Only emit the const when set, so the trait default (`false`) stands.
    let flat = flat.then(|| quote! { const FLAT: bool = true; });

    // Scan items for `#[method]`s and lifecycle markers (a fn may carry more
    // than one, e.g. `#[on_init] #[on_turn]`).
    let mut methods: Vec<MethodInfo> = Vec::new();
    let mut lifecycle = Lifecycle::default();
    for item in &item_impl.items {
        if let ImplItem::Fn(f) = item {
            refuse_stray_call_id(f)?;
            for marker in MARKERS.iter().filter(|m| has_marker(&f.attrs, m)) {
                match *marker {
                    "method" => methods.push(MethodInfo::parse(f)?),
                    kind => lifecycle.set(kind, &f.sig.ident)?,
                }
            }
        }
    }

    let (ig, _tg, wc) = item_impl.generics.split_for_impl();

    let mut wrappers = Vec::new();
    let mut wrapper_idents = Vec::new();
    for m in &methods {
        let wrapper = Ident::new(
            &format!("__{}_{}", self_ident.unraw(), m.ident.unraw()),
            Span::call_site(),
        );
        let args_ty = &m.args_ty;
        let fn_ident = &m.ident;
        let name = m.ident.unraw().to_string();
        let desc = &m.doc;
        // Only emit the const when set, so the trait default (`false`) stands.
        let defer = m
            .defer_loading
            .map(|v| quote! { const DEFER_LOADING: bool = #v; });
        let eager = m.eager_input_streaming.map(|v| {
            quote! {
                const EAGER_INPUT_STREAMING: ::core::option::Option<bool> =
                    ::core::option::Option::Some(#v);
            }
        });
        // Method-level `strict` overrides the tool-level default.
        let strict = m
            .strict
            .or(tool_strict)
            .map(|v| quote! { const STRICT: bool = #v; });
        // Emit `ALLOWED_CALLERS` only when the method opts in; the idents are
        // `AllowedCaller` const-fn constructor names, so they compose directly.
        let allowed = (!m.allowed_callers.is_empty()).then(|| {
            let callers = &m.allowed_callers;
            quote! {
                const ALLOWED_CALLERS:
                    &'static [::misanthropic::tool::AllowedCaller] = &[
                    #( ::misanthropic::tool::AllowedCaller::#callers() ),*
                ];
            }
        });

        let handler = if m.params.iter().any(Param::is_call_id) {
            erased_method(m, &wrapper, &self_ty, &ig, wc)
        } else {
            quote! {
                #[automatically_derived]
                #[::misanthropic::__derive::async_trait::async_trait]
                impl #ig ::misanthropic::tool::Method<#self_ty>
                    for #wrapper #wc
                {
                    type Args = #args_ty;
                    async fn run(
                        &self,
                        state: &mut #self_ty,
                        args: #args_ty,
                    ) -> ::core::result::Result<
                        ::misanthropic::prompt::message::Content,
                        ::misanthropic::prompt::message::Content,
                    > {
                        state.#fn_ident(args).await
                    }
                }
            }
        };

        let order_test = order_test(&self_ident, m);
        wrappers.push(quote! {
            #order_test

            #[doc(hidden)]
            #[allow(non_camel_case_types)]
            struct #wrapper;

            #[automatically_derived]
            impl ::misanthropic::tool::ToolArgs for #args_ty {
                const NAME: &'static str = #name;
                const DESCRIPTION: &'static str = #desc;
                #defer
                #eager
                #strict
                #allowed
            }

            #handler
        });
        wrapper_idents.push(wrapper);
    }

    let lifecycle_methods = lifecycle.delegations();
    let connect_method = lifecycle.tool_connect();
    let subscribe_method = lifecycle.tool_subscribe();
    // `#[async_trait]` is only needed on the `Methods` impl when it overrides
    // an async lifecycle method; `methods()`/`NAME` alone aren't async.
    let methods_async = if lifecycle_methods.is_empty() {
        quote! {}
    } else {
        quote! { #[::misanthropic::__derive::async_trait::async_trait] }
    };

    let box_err = quote! {
        ::std::boxed::Box<
            dyn ::std::error::Error + ::core::marker::Send + ::core::marker::Sync,
        >
    };

    Ok(quote! {
        #(#wrappers)*

        #[automatically_derived]
        #methods_async
        impl #ig ::misanthropic::tool::Methods for #self_ty #wc {
            const NAME: &'static str = #tool_name;
            #flat

            fn methods(
                &self,
            ) -> ::std::vec::Vec<
                ::std::boxed::Box<dyn ::misanthropic::tool::ErasedMethod<Self>>,
            > {
                ::std::vec![
                    #(
                        ::std::boxed::Box::new(#wrapper_idents)
                            as ::std::boxed::Box<
                                dyn ::misanthropic::tool::ErasedMethod<Self>,
                            >
                    ),*
                ]
            }

            #(#lifecycle_methods)*
        }

        // Concrete `impl Tool` so the type is usable directly (no `Typed`
        // wrapper). Routing/definitions reuse the shared `Methods` helpers;
        // lifecycle forwards to the `Methods` impl above.
        #[automatically_derived]
        #[::misanthropic::__derive::async_trait::async_trait]
        impl #ig ::misanthropic::tool::Tool for #self_ty #wc {
            #connect_method
            #subscribe_method

            fn name(&self) -> &str {
                <Self as ::misanthropic::tool::Methods>::NAME
            }

            fn definitions(
                &self,
            ) -> ::std::vec::Vec<::misanthropic::tool::MethodDef> {
                ::misanthropic::tool::methods_definitions(self)
            }

            async fn call(
                &mut self,
                call: ::misanthropic::tool::Use,
            ) -> ::misanthropic::tool::Result {
                ::misanthropic::tool::dispatch_methods(self, call).await
            }

            async fn save_json(
                &mut self,
            ) -> ::misanthropic::__derive::serde_json::Value {
                <Self as ::misanthropic::tool::Methods>::save_json(self).await
            }

            async fn load_json(
                &mut self,
                json: ::misanthropic::__derive::serde_json::Value,
            ) -> ::core::result::Result<(), ::std::string::String> {
                <Self as ::misanthropic::tool::Methods>::load_json(self, json)
                    .await
            }

            async fn on_init(
                &mut self,
                prompt: &mut ::misanthropic::Prompt,
            ) -> ::core::result::Result<(), #box_err> {
                <Self as ::misanthropic::tool::Methods>::on_init(self, prompt)
                    .await
            }

            async fn on_turn(
                &mut self,
                prompt: &mut ::misanthropic::Prompt,
            ) -> ::core::result::Result<(), #box_err> {
                <Self as ::misanthropic::tool::Methods>::on_turn(self, prompt)
                    .await
            }

            async fn on_teardown(
                &mut self,
                prompt: &mut ::misanthropic::Prompt,
            ) -> ::core::result::Result<(), #box_err> {
                <Self as ::misanthropic::tool::Methods>::on_teardown(
                    self, prompt,
                )
                .await
            }
        }
    })
}

/// The wrapper impl of a `#[method]` fn with a `#[call_id]` parameter:
/// `ErasedMethod` itself, the one trait whose handler sees the `Use`. The
/// wrapper has no `Method` impl, so the blanket one doesn't overlap.
fn erased_method(
    m: &MethodInfo,
    wrapper: &Ident,
    self_ty: &Type,
    ig: &syn::ImplGenerics,
    wc: Option<&syn::WhereClause>,
) -> TokenStream {
    let args_ty = &m.args_ty;
    let fn_ident = &m.ident;
    let params = m.params.iter().map(|param| match param {
        Param::Args => quote! { args },
        // At the parameter's type, so that is where a wrong one is reported.
        Param::CallId(span) => quote_spanned! { *span => call.id },
    });
    quote! {
        #[automatically_derived]
        #[::misanthropic::__derive::async_trait::async_trait]
        impl #ig ::misanthropic::tool::ErasedMethod<#self_ty>
            for #wrapper #wc
        {
            fn name(&self) -> &'static str {
                <#args_ty as ::misanthropic::tool::ToolArgs>::NAME
            }

            fn definition(&self) -> ::misanthropic::tool::CustomMethodDef {
                <#args_ty as ::misanthropic::tool::ToolArgs>::definition()
            }

            async fn dispatch(
                &self,
                state: &mut #self_ty,
                call: ::misanthropic::tool::Use,
            ) -> ::core::result::Result<
                ::misanthropic::prompt::message::Content,
                ::misanthropic::prompt::message::Content,
            > {
                let args =
                    <#args_ty as ::misanthropic::tool::ToolArgs>::from_input(
                        call.input,
                    )?;
                state.#fn_ident(#(#params),*).await
            }
        }
    }
}

/// With `schema-order-check`, a `#[cfg(test)]` test that builds `m`'s
/// definition, so args declaring a required field after an optional one fail
/// the author's own `cargo test` — `#[tool]` can't see the struct's fields to
/// reject it at compile time the way `#[derive(ToolArgs)]` does.
///
/// Named `__misanthropic_schema_order_{tool}_{method}`, snake-cased so it
/// needs no lint allow. It sits beside the impl rather than in a module: a
/// module can't see fn-local items, so an impl in a fn body would stop
/// compiling under `cfg(test)` instead of only warning
/// (`unnameable_test_items`) that the test can't be collected.
fn order_test(self_ident: &Ident, m: &MethodInfo) -> TokenStream {
    if !cfg!(feature = "schema-order-check") {
        return TokenStream::new();
    }
    let test = Ident::new(
        &format!(
            "__misanthropic_schema_order_{}",
            snake_case(&format!("{self_ident}_{}", m.ident))
        ),
        Span::call_site(),
    );
    let args_ty = &m.args_ty;
    quote! {
        #[cfg(test)]
        #[test]
        fn #test() {
            let _ = <#args_ty as ::misanthropic::tool::ToolArgs>::definition();
        }
    }
}

/// `CamelCase` / `snake_case` / `r#raw` → lint-clean `snake_case`: words split
/// before each capital that starts one (`HTTPTool` → `http_tool`), `_` runs
/// collapsed, no leading or trailing `_`.
fn snake_case(ident: &str) -> String {
    let chars: Vec<char> = ident.replace("r#", "").chars().collect();
    let spaced: String = chars
        .iter()
        .enumerate()
        .flat_map(|(i, &c)| {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1);
            let starts_word = c.is_uppercase()
                && prev.is_some_and(|p| {
                    p.is_lowercase()
                        || p.is_ascii_digit()
                        || (p.is_uppercase()
                            && next.is_some_and(|n| n.is_lowercase()))
                });
            starts_word
                .then_some('_')
                .into_iter()
                .chain(c.to_lowercase())
        })
        .collect();
    spaced
        .split('_')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

/// One `#[method]` fn: its name, doc, `Args` type, parameters in order, and
/// optional `defer_loading` / `eager_input_streaming` / `strict` /
/// `allowed_callers` overrides (from `#[method(…)]`).
struct MethodInfo {
    ident: Ident,
    doc: String,
    args_ty: Type,
    params: Vec<Param>,
    defer_loading: Option<bool>,
    eager_input_streaming: Option<bool>,
    strict: Option<bool>,
    allowed_callers: Vec<Ident>,
}

impl MethodInfo {
    fn parse(f: &ImplItemFn) -> syn::Result<Self> {
        let MethodArgs {
            defer_loading,
            eager_input_streaming,
            strict,
            allowed_callers,
        } = parse_method_args(&f.attrs)?;
        let (args_ty, params) = method_params(&f.sig)?;
        Ok(Self {
            ident: f.sig.ident.clone(),
            doc: doc_string(&f.attrs),
            args_ty,
            params,
            defer_loading,
            eager_input_streaming,
            strict,
            allowed_callers,
        })
    }
}

/// The parsed `#[method(…)]` keys.
#[derive(Default)]
struct MethodArgs {
    defer_loading: Option<bool>,
    eager_input_streaming: Option<bool>,
    strict: Option<bool>,
    allowed_callers: Vec<Ident>,
}

/// Parse the `#[method(…)]` attribute's keys: `defer_loading`,
/// `eager_input_streaming` and `strict` (bare or `= true|false`) and
/// `allowed_callers(…)`. A bare `#[method]` has no keys.
fn parse_method_args(attrs: &[Attribute]) -> syn::Result<MethodArgs> {
    let mut args = MethodArgs::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("method")) {
        // A bare `#[method]` (path-only) carries no keys to parse.
        if matches!(attr.meta, syn::Meta::Path(_)) {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("defer_loading") {
                args.defer_loading = Some(parse_bool_flag(&meta)?);
                Ok(())
            } else if meta.path.is_ident("eager_input_streaming") {
                args.eager_input_streaming = Some(parse_bool_flag(&meta)?);
                Ok(())
            } else if meta.path.is_ident("strict") {
                args.strict = Some(parse_bool_flag(&meta)?);
                Ok(())
            } else if meta.path.is_ident("allowed_callers") {
                args.allowed_callers = parse_allowed_callers(&meta)?;
                Ok(())
            } else {
                Err(meta.error(
                    "unknown `method` key; expected `defer_loading`, \
                     `eager_input_streaming`, `strict`, or `allowed_callers`",
                ))
            }
        })?;
    }
    Ok(args)
}

/// What a parameter of a `#[method]` fn, after `self`, receives.
enum Param {
    /// The deserialized `Args`.
    Args,
    /// The call's id (`#[call_id]`), into a type written here.
    CallId(Span),
}

impl Param {
    fn is_call_id(&self) -> bool {
        matches!(self, Self::CallId(_))
    }
}

/// An error for a `#[call_id]` parameter of a fn that no call runs, which
/// would otherwise be dropped in silence.
fn refuse_stray_call_id(f: &ImplItemFn) -> syn::Result<()> {
    let stray = f.sig.inputs.iter().find(
        |arg| matches!(arg, FnArg::Typed(pt) if has_marker(&pt.attrs, CALL_ID)),
    );
    match stray {
        Some(arg) if !has_marker(&f.attrs, "method") => {
            Err(syn::Error::new_spanned(
                arg,
                "only a `#[method]` fn has a call, and so a `#[call_id]`",
            ))
        }
        _ => Ok(()),
    }
}

/// The `Args` type of a `#[method]` fn and its parameters in order: it must
/// take `&mut self` (or `&self`), exactly one `Args` and at most one
/// `#[call_id]`.
fn method_params(sig: &Signature) -> syn::Result<(Type, Vec<Param>)> {
    let mut has_receiver = false;
    let mut args_ty = Vec::new();
    let mut params = Vec::new();
    for arg in &sig.inputs {
        match arg {
            FnArg::Receiver(_) => has_receiver = true,
            FnArg::Typed(pt) if has_marker(&pt.attrs, CALL_ID) => {
                if params.iter().any(Param::is_call_id) {
                    return Err(syn::Error::new_spanned(
                        pt,
                        "a `#[method]` fn has one call, so at most one \
                         `#[call_id]` parameter",
                    ));
                }
                params.push(Param::CallId(pt.ty.span()));
            }
            FnArg::Typed(pt) => {
                args_ty.push(&pt.ty);
                params.push(Param::Args);
            }
        }
    }
    if !has_receiver {
        return Err(syn::Error::new_spanned(
            &sig.inputs,
            "a `#[method]` fn must take a `self` receiver",
        ));
    }
    match args_ty.as_slice() {
        [ty] => Ok((Type::clone(ty), params)),
        _ => Err(syn::Error::new_spanned(
            &sig.inputs,
            "a `#[method]` fn must take exactly one argument besides `self` \
             (its `Args` type, deriving `Deserialize` + `JsonSchema`) and an \
             optional `#[call_id]` one",
        )),
    }
}

/// Lifecycle hooks discovered in the impl, each delegating to a tagged fn.
#[derive(Default)]
struct Lifecycle {
    /// `#[connect]` — sync, on `Tool` directly (not routed through `Methods`).
    connect: Option<Ident>,
    /// `#[subscribe]` — sync, on `Tool` directly (not routed through `Methods`).
    subscribe: Option<Ident>,
    on_init: Option<Ident>,
    on_turn: Option<Ident>,
    on_teardown: Option<Ident>,
    save_json: Option<Ident>,
    load_json: Option<Ident>,
}

impl Lifecycle {
    fn set(&mut self, kind: &str, fn_ident: &Ident) -> syn::Result<()> {
        let slot = match kind {
            "connect" => &mut self.connect,
            "subscribe" => &mut self.subscribe,
            "on_init" => &mut self.on_init,
            "on_turn" => &mut self.on_turn,
            "on_teardown" => &mut self.on_teardown,
            "save_json" => &mut self.save_json,
            "load_json" => &mut self.load_json,
            _ => unreachable!("kind is one of MARKERS minus `method`"),
        };
        if let Some(existing) = slot {
            return Err(syn::Error::new_spanned(
                fn_ident,
                format!("`#[{kind}]` is already set on `{existing}`"),
            ));
        }
        *slot = Some(fn_ident.clone());
        Ok(())
    }

    fn delegations(&self) -> Vec<TokenStream> {
        let mut out = Vec::new();
        let box_err = quote! {
            ::std::boxed::Box<
                dyn ::std::error::Error
                    + ::core::marker::Send
                    + ::core::marker::Sync,
            >
        };
        if let Some(f) = &self.on_init {
            out.push(quote! {
                async fn on_init(
                    &mut self,
                    prompt: &mut ::misanthropic::Prompt,
                ) -> ::core::result::Result<(), #box_err> {
                    self.#f(prompt).await
                }
            });
        }
        if let Some(f) = &self.on_turn {
            out.push(quote! {
                async fn on_turn(
                    &mut self,
                    prompt: &mut ::misanthropic::Prompt,
                ) -> ::core::result::Result<(), #box_err> {
                    self.#f(prompt).await
                }
            });
        }
        if let Some(f) = &self.on_teardown {
            out.push(quote! {
                async fn on_teardown(
                    &mut self,
                    prompt: &mut ::misanthropic::Prompt,
                ) -> ::core::result::Result<(), #box_err> {
                    self.#f(prompt).await
                }
            });
        }
        if let Some(f) = &self.save_json {
            out.push(quote! {
                async fn save_json(
                    &mut self,
                ) -> ::misanthropic::__derive::serde_json::Value {
                    self.#f().await
                }
            });
        }
        if let Some(f) = &self.load_json {
            out.push(quote! {
                async fn load_json(
                    &mut self,
                    json: ::misanthropic::__derive::serde_json::Value,
                ) -> ::core::result::Result<(), ::std::string::String> {
                    self.#f(json).await
                }
            });
        }
        out
    }

    /// The `Tool::connect` override, when a `#[connect]` fn is present. Unlike
    /// the async hooks, `connect` is sync and lives on `Tool` directly, so it's
    /// spliced into the `impl Tool` block rather than the `Methods` impl.
    fn tool_connect(&self) -> Option<TokenStream> {
        self.connect.as_ref().map(|f| {
            quote! {
                fn connect(
                    &mut self,
                    mailbox: ::misanthropic::tool::Mailbox,
                ) {
                    self.#f(mailbox)
                }
            }
        })
    }

    /// The `Tool::subscribe` override, when a `#[subscribe]` fn is present. Like
    /// `#[connect]`, it's sync and on `Tool` directly, so it's spliced into the
    /// `impl Tool` block.
    fn tool_subscribe(&self) -> Option<TokenStream> {
        self.subscribe.as_ref().map(|f| {
            quote! {
                fn subscribe(
                    &mut self,
                ) -> ::core::option::Option<
                    ::misanthropic::tool::Notifications,
                > {
                    self.#f()
                }
            }
        })
    }
}

fn has_marker(attrs: &[Attribute], name: &str) -> bool {
    attrs.iter().any(|a| a.path().is_ident(name))
}

/// Strip our marker attributes from every fn (and its parameters) so the impl
/// can be re-emitted as ordinary inherent methods.
fn strip_markers(item_impl: &mut ItemImpl) {
    for item in &mut item_impl.items {
        if let ImplItem::Fn(f) = item {
            f.attrs
                .retain(|a| !MARKERS.iter().any(|m| a.path().is_ident(m)));
            for arg in &mut f.sig.inputs {
                if let FnArg::Typed(pt) = arg {
                    pt.attrs.retain(|a| !a.path().is_ident(CALL_ID));
                }
            }
        }
    }
}

/// The parsed `#[tool(…)]` keys: an optional `name = "…"`, a bare `flat`, and
/// an optional `strict` applying to every method (overridable per method).
#[derive(Default)]
struct ToolAttr {
    name: Option<String>,
    flat: bool,
    strict: Option<bool>,
}

/// Parse the `#[tool(…)]` attribute tokens. See [`ToolAttr`].
fn parse_tool_attr(attr: TokenStream) -> syn::Result<ToolAttr> {
    let mut parsed = ToolAttr::default();
    if attr.is_empty() {
        return Ok(parsed);
    }
    let parser = syn::meta::parser(|meta| {
        if meta.path.is_ident("name") {
            parsed.name = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        } else if meta.path.is_ident("flat") {
            parsed.flat = true;
            Ok(())
        } else if meta.path.is_ident("strict") {
            parsed.strict = Some(parse_bool_flag(&meta)?);
            Ok(())
        } else {
            Err(meta.error(
                "unknown `tool` key; expected `name`, `flat`, or `strict`",
            ))
        }
    });
    parser.parse2(attr)?;
    Ok(parsed)
}

/// The last path segment ident of the impl's self type, used to mangle wrapper
/// struct names (always a valid ident, unlike a custom `name = "…"`).
fn self_ty_ident(ty: &Type) -> syn::Result<Ident> {
    if let Type::Path(tp) = ty
        && let Some(seg) = tp.path.segments.last()
    {
        return Ok(seg.ident.clone());
    }
    Err(syn::Error::new_spanned(
        ty,
        "`#[tool]` requires a path self type, e.g. `impl Notepad { … }`",
    ))
}

#[cfg(test)]
mod tests {
    use super::snake_case;

    #[test]
    fn snake_case_is_lint_clean() {
        assert_eq!(snake_case("Calc_add"), "calc_add");
        assert_eq!(snake_case("SonarB_ping"), "sonar_b_ping");
        assert_eq!(snake_case("HTTPTool_get_url"), "http_tool_get_url");
        assert_eq!(snake_case("Tool2Go_r#type"), "tool2_go_type");
        assert_eq!(snake_case("Foo__Bar__baz_"), "foo_bar_baz");
    }
}
