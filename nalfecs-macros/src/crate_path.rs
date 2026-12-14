use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream};
use quote::quote;

/// The path of the `nalfecs` crate as the calling crate sees it, so the
/// generated code also works when the dependency is renamed
/// (`ecs = { package = "nalfecs", ... }`).
///
/// `FoundCrate::Itself` is also reported for nalfecs' doctests and examples,
/// where `crate` would be the wrong crate, so it maps to `::nalfecs`; the
/// library itself declares `extern crate self as nalfecs;` for that case.
pub fn nalfecs() -> TokenStream {
    let name = match crate_name("nalfecs") {
        Ok(FoundCrate::Name(name)) => name,
        Ok(FoundCrate::Itself) | Err(_) => "nalfecs".to_owned(),
    };
    let ident = syn::Ident::new(&name, Span::call_site());
    quote! { ::#ident }
}
