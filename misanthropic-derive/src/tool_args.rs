//! `#[derive(ToolArgs)]` — generate `impl misanthropic::tool::ToolArgs`.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{DeriveInput, Ident, LitStr};

use crate::util::{doc_string, parse_allowed_callers, parse_bool_flag};

/// Expand `#[derive(ToolArgs)]` on `input`.
///
/// `NAME` defaults to the struct ident, `DESCRIPTION` to its doc comment; both
/// are overridable via `#[tool(name = "…", description = "…")]`. A bare
/// `#[tool(defer_loading)]` (or `defer_loading = true`) sets
/// [`ToolArgs::DEFER_LOADING`]; a bare `#[tool(strict)]` (or `strict = true`)
/// sets [`ToolArgs::STRICT`]; a bare `#[tool(eager_input_streaming)]` sets
/// [`ToolArgs::EAGER_INPUT_STREAMING`].
pub fn derive(input: TokenStream) -> syn::Result<TokenStream> {
    let input: DeriveInput = syn::parse2(input)?;
    let ident = &input.ident;

    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut defer_loading: Option<bool> = None;
    let mut eager_input_streaming: Option<bool> = None;
    let mut strict: Option<bool> = None;
    let mut allowed_callers: Vec<Ident> = Vec::new();
    for attr in &input.attrs {
        if attr.path().is_ident("tool") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("name") {
                    name = Some(meta.value()?.parse::<LitStr>()?.value());
                    Ok(())
                } else if meta.path.is_ident("description") {
                    description =
                        Some(meta.value()?.parse::<LitStr>()?.value());
                    Ok(())
                } else if meta.path.is_ident("defer_loading") {
                    defer_loading = Some(parse_bool_flag(&meta)?);
                    Ok(())
                } else if meta.path.is_ident("eager_input_streaming") {
                    eager_input_streaming = Some(parse_bool_flag(&meta)?);
                    Ok(())
                } else if meta.path.is_ident("strict") {
                    strict = Some(parse_bool_flag(&meta)?);
                    Ok(())
                } else if meta.path.is_ident("allowed_callers") {
                    allowed_callers = parse_allowed_callers(&meta)?;
                    Ok(())
                } else {
                    Err(meta.error(
                        "unknown `tool` key; expected `name`, `description`, \
                         `defer_loading`, `eager_input_streaming`, `strict`, \
                         or `allowed_callers`",
                    ))
                }
            })?;
        }
    }

    let name = name.unwrap_or_else(|| ident.to_string());
    let description = description.unwrap_or_else(|| doc_string(&input.attrs));
    // Only emit the consts when set, so the trait defaults stand.
    let defer =
        defer_loading.map(|v| quote! { const DEFER_LOADING: bool = #v; });
    let eager = eager_input_streaming.map(|v| {
        quote! {
            const EAGER_INPUT_STREAMING: ::core::option::Option<bool> =
                ::core::option::Option::Some(#v);
        }
    });
    let strict = strict.map(|v| quote! { const STRICT: bool = #v; });
    let allowed = (!allowed_callers.is_empty()).then(|| {
        quote! {
            const ALLOWED_CALLERS:
                &'static [::misanthropic::tool::AllowedCaller] = &[
                #( ::misanthropic::tool::AllowedCaller::#allowed_callers() ),*
            ];
        }
    });

    let (impl_generics, ty_generics, where_clause) =
        input.generics.split_for_impl();

    // Emitted beside the impl, so an ordering error doesn't cascade into
    // "`ToolArgs` is not implemented" at every use site.
    #[cfg(feature = "schema-order-check")]
    let order = crate::order::check(&input)
        .err()
        .map(syn::Error::into_compile_error);
    #[cfg(not(feature = "schema-order-check"))]
    let order: Option<TokenStream> = None;

    Ok(quote! {
        #order
        #[automatically_derived]
        impl #impl_generics ::misanthropic::tool::ToolArgs
            for #ident #ty_generics #where_clause
        {
            const NAME: &'static str = #name;
            const DESCRIPTION: &'static str = #description;
            #defer
            #eager
            #strict
            #allowed
        }
    })
}
