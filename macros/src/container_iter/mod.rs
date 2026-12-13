mod access_type;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{ToTokens, quote};

use crate::container_iter::access_type::AccessType;

/// `container_iter!(<A, mut B>, &mut view)`
struct InputForIter {
    generic_types: Vec<AccessType>,
    view: syn::Expr,
}

/// `container_get!(<A, mut B>, &mut view, object_index)`
struct InputForGet {
    generic_types: Vec<AccessType>,
    view: syn::Expr,
    object_index: syn::Expr,
}

/// `object_container_iter!(<A, mut B>, &mut object_container_view)`
struct InputForObjectContainerIter {
    generic_types: Vec<AccessType>,
    object_container_view: syn::Expr,
}

fn parse_generic_types(input: syn::parse::ParseStream) -> syn::Result<Vec<AccessType>> {
    input.parse::<syn::Token![<]>()?;

    let generic_types =
        syn::punctuated::Punctuated::<AccessType, syn::Token![,]>::parse_separated_nonempty(input)?
            .into_iter()
            .collect();

    input.parse::<syn::Token![>]>()?;

    Ok(generic_types)
}

impl syn::parse::Parse for InputForIter {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let generic_types = parse_generic_types(input)?;
        input.parse::<syn::Token![,]>()?;
        let view = input.parse::<syn::Expr>()?;
        input.parse::<Option<syn::Token![,]>>()?;

        Ok(Self {
            generic_types,
            view,
        })
    }
}

impl syn::parse::Parse for InputForGet {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let generic_types = parse_generic_types(input)?;
        input.parse::<syn::Token![,]>()?;
        let view = input.parse::<syn::Expr>()?;
        input.parse::<syn::Token![,]>()?;
        let object_index = input.parse::<syn::Expr>()?;
        input.parse::<Option<syn::Token![,]>>()?;

        Ok(Self {
            generic_types,
            view,
            object_index,
        })
    }
}

impl syn::parse::Parse for InputForObjectContainerIter {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let generic_types = parse_generic_types(input)?;
        input.parse::<syn::Token![,]>()?;
        let object_container_view = input.parse::<syn::Expr>()?;
        input.parse::<Option<syn::Token![,]>>()?;

        Ok(Self {
            generic_types,
            object_container_view,
        })
    }
}

/// The macros' own locals have mixed-site hygiene, so they can neither
/// shadow nor be shadowed by the caller's variables.
fn local(name: &str) -> syn::Ident {
    syn::Ident::new(name, Span::mixed_site())
}

fn indexed_ident(prefix: &str, index: usize) -> syn::Ident {
    local(&format!("{prefix}_{index}"))
}

fn number_of_components_literal(generic_types: &[AccessType]) -> syn::LitInt {
    syn::LitInt::new(&generic_types.len().to_string(), Span::call_site())
}

/// Takes the component containers out of `containers` (a
/// `nalfecs::ComponentContainerSplitter`), then checks that their lengths
/// match:
///
/// ```text
/// let container_0 = containers.next_immutable::<A>();
/// let container_1 = containers.next_mutable::<B>();
/// assert_eq!(container_0.len(), container_1.len(), "...");
/// ```
fn container_definitions(generic_types: &[AccessType]) -> TokenStream2 {
    let containers = local("containers");
    let iter = local("iter");
    let container_0 = indexed_ident("container", 0);
    let definitions: TokenStream2 = generic_types
        .iter()
        .enumerate()
        .map(|(index, generic_type)| {
            let container_varname = indexed_ident("container", index);
            match generic_type {
                AccessType::Immutable(ty) => quote! {
                    let #container_varname = #containers.next_immutable::<#ty>();
                },
                AccessType::Mutable(ty) => quote! {
                    let #container_varname = #containers.next_mutable::<#ty>();
                },
            }
        })
        .collect();

    let len_asserts: TokenStream2 = (1..generic_types.len())
        .map(|index| {
            let container_varname = indexed_ident("container", index);
            let msg_literal =
                format!("component length mismatch, component indices = (0, {index})");

            quote! {
                ::core::assert_eq!(#container_0.len(), #container_varname.len(), #msg_literal);
            }
        })
        .collect();

    quote! {
        let mut #containers = #iter.split();
        #definitions
        #len_asserts
    }
}

/// Zips the iterators of the component containers. The first one also yields
/// the index of the object. Returns the zipped iterator expression and the
/// pattern destructuring its items:
///
/// ```text
/// container_0.iter_with_index().zip(container_1.iter_mut().zip(container_2.iter()))
/// (component_0, (component_1, component_2))
/// ```
fn zipped_iter_and_pattern(generic_types: &[AccessType]) -> (TokenStream2, TokenStream2) {
    let iter_calls = generic_types
        .iter()
        .enumerate()
        .map(|(index, generic_type)| {
            let container_varname = indexed_ident("container", index);
            let container_iter_method = match (index, generic_type) {
                (0, AccessType::Immutable(_)) => quote! { iter_with_index },
                (0, AccessType::Mutable(_)) => quote! { iter_mut_with_index },
                (_, AccessType::Immutable(_)) => quote! { iter },
                (_, AccessType::Mutable(_)) => quote! { iter_mut },
            };

            quote! { #container_varname.#container_iter_method() }
        })
        .rev()
        .reduce(|acc, iter_call| quote! { #iter_call.zip(#acc) })
        .expect("at least one type has to be defined");

    let pattern = (0..generic_types.len())
        .rev()
        .map(|index| {
            let component_varname = indexed_ident("component", index);
            quote! { #component_varname }
        })
        .reduce(|acc, component_varname| quote! { (#component_varname, #acc) })
        .expect("at least one type has to be defined");

    (iter_calls, pattern)
}

fn component_enumeration(generic_types: &[AccessType]) -> TokenStream2 {
    (0..generic_types.len())
        .map(|index| {
            let component_varname = indexed_ident("component", index);
            quote! { #component_varname, }
        })
        .collect()
}

impl ToTokens for InputForIter {
    fn to_tokens(&self, tokens: &mut TokenStream2) {
        let krate = crate::crate_path::nalfecs();
        let view_expr = &self.view;
        let view = local("view");
        let iter = local("iter");
        let object_container_index = local("object_container_index");
        let object_index_in_object_container = local("object_index_in_object_container");
        let object_index = local("object_index");
        let component_0 = indexed_ident("component", 0);
        let number_of_components_literal = number_of_components_literal(&self.generic_types);
        let container_definitions = container_definitions(&self.generic_types);
        let (container_iter_zips, zip_pattern) = zipped_iter_and_pattern(&self.generic_types);
        let component_enumeration = component_enumeration(&self.generic_types);

        tokens.extend(quote! {
            {
                let #view: &mut #krate::ComponentView<'_> = #view_expr;

                ::core::assert_eq!(
                    #view.number_of_components(),
                    #number_of_components_literal,
                    "number of components do not match with view descriptor",
                );

                #view.object_container_views_mut().flat_map(|#iter| {
                    let #object_container_index = #iter.object_container_index().expect(
                        "object container index is missing; the view must come from Container::lock_view",
                    );

                    #container_definitions

                    #container_iter_zips.map(move |#zip_pattern| {
                        let (#object_index_in_object_container, #component_0) = #component_0;
                        let #object_index = #krate::ObjectIndex::new(
                            #object_container_index,
                            #object_index_in_object_container,
                        );
                        (#object_index, #component_enumeration)
                    })
                })
            }
        });
    }
}

impl ToTokens for InputForGet {
    fn to_tokens(&self, tokens: &mut TokenStream2) {
        let krate = crate::crate_path::nalfecs();
        let view_expr = &self.view;
        let object_index_expr = &self.object_index;
        let view = local("view");
        let iter = local("iter");
        let object_index = local("object_index");
        let component_index = local("component_index");
        let number_of_components_literal = number_of_components_literal(&self.generic_types);
        let container_definitions = container_definitions(&self.generic_types);

        let component_gets: TokenStream2 = self
            .generic_types
            .iter()
            .enumerate()
            .map(|(index, generic_type)| {
                let container_varname = indexed_ident("container", index);
                match generic_type {
                    AccessType::Immutable(_) => quote! {
                        #container_varname.get(#component_index)?,
                    },
                    AccessType::Mutable(_) => quote! {
                        #container_varname.get_mut(#component_index)?,
                    },
                }
            })
            .collect();

        tokens.extend(quote! {
            {
                let #view: &mut #krate::ComponentView<'_> = #view_expr;
                let #object_index: #krate::ObjectIndex = #object_index_expr;

                ::core::assert_eq!(
                    #view.number_of_components(),
                    #number_of_components_literal,
                    "number of components do not match with view descriptor",
                );

                #view.object_container_view_mut(#object_index.object_container_index())
                    .and_then(|#iter| {
                        #container_definitions

                        let #component_index = #krate::ComponentIndex::from(
                            #object_index.object_index_in_object_container(),
                        );

                        ::core::option::Option::Some((
                            #component_gets
                        ))
                    })
            }
        });
    }
}

impl ToTokens for InputForObjectContainerIter {
    fn to_tokens(&self, tokens: &mut TokenStream2) {
        let krate = crate::crate_path::nalfecs();
        let object_container_view = &self.object_container_view;
        let iter = local("iter");
        let component_0 = indexed_ident("component", 0);
        let number_of_components_literal = number_of_components_literal(&self.generic_types);
        let container_definitions = container_definitions(&self.generic_types);
        let (container_iter_zips, zip_pattern) = zipped_iter_and_pattern(&self.generic_types);
        let component_enumeration = component_enumeration(&self.generic_types);

        tokens.extend(quote! {
            {
                let #iter: &mut #krate::ComponentViewIterator<'_> = #object_container_view;

                ::core::assert_eq!(
                    #iter.number_of_components(),
                    #number_of_components_literal,
                    "number of components do not match with view descriptor",
                );

                #container_definitions

                #container_iter_zips.map(move |#zip_pattern| {
                    let (_, #component_0) = #component_0;
                    (#component_enumeration)
                })
            }
        });
    }
}

pub fn container_iter(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as InputForIter);
    input.into_token_stream().into()
}

pub fn container_get(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as InputForGet);
    input.into_token_stream().into()
}

pub fn object_container_iter(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as InputForObjectContainerIter);
    input.into_token_stream().into()
}
