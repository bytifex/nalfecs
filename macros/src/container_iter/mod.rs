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
/// `nalfecs::ComponentContainerSplitter`). They are stored densely, position
/// `i` of each belonging to the same object, so they all have the same
/// length:
///
/// ```text
/// let mut containers = iter.split();
/// let container_0 = containers.next_immutable::<A>();
/// let container_1 = containers.next_mutable::<B>();
/// ```
fn container_definitions(generic_types: &[AccessType]) -> TokenStream2 {
    let containers = local("containers");
    let iter = local("iter");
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

    quote! {
        let mut #containers = #iter.split();
        #definitions
    }
}

/// Zips the slice iterators of the component containers, optionally preceded
/// by the object indices. Returns the zipped iterator expression and the
/// pattern destructuring its items:
///
/// ```text
/// containers.object_indices().iter()
///     .zip(container_0.iter().zip(container_1.iter_mut()))
/// (object_index_in_object_container, (component_0, component_1))
/// ```
fn zipped_iter_and_pattern(
    generic_types: &[AccessType],
    with_object_indices: bool,
) -> (TokenStream2, TokenStream2) {
    let containers = local("containers");
    let object_index_in_object_container = local("object_index_in_object_container");

    let mut parts: Vec<(TokenStream2, TokenStream2)> = Vec::new();
    if with_object_indices {
        parts.push((
            quote! { #containers.object_indices().iter() },
            quote! { #object_index_in_object_container },
        ));
    }
    parts.extend(
        generic_types
            .iter()
            .enumerate()
            .map(|(index, generic_type)| {
                let container_varname = indexed_ident("container", index);
                let component_varname = indexed_ident("component", index);
                let iter_call = match generic_type {
                    AccessType::Immutable(_) => quote! { #container_varname.iter() },
                    AccessType::Mutable(_) => quote! { #container_varname.iter_mut() },
                };
                (iter_call, quote! { #component_varname })
            }),
    );

    parts
        .into_iter()
        .rev()
        .reduce(|(acc_iter, acc_pattern), (iter_call, pattern)| {
            (
                quote! { #iter_call.zip(#acc_iter) },
                quote! { (#pattern, #acc_pattern) },
            )
        })
        .expect("at least one type has to be defined")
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
        let number_of_components_literal = number_of_components_literal(&self.generic_types);
        let container_definitions = container_definitions(&self.generic_types);
        let (container_iter_zips, zip_pattern) = zipped_iter_and_pattern(&self.generic_types, true);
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
                        let #object_index = #krate::ObjectIndex::new(
                            #object_container_index,
                            *#object_index_in_object_container,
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
        let containers = local("containers");
        let position = local("position");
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
                        #container_varname.get(#position)?,
                    },
                    AccessType::Mutable(_) => quote! {
                        #container_varname.get_mut(#position)?,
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

                        let #position = #containers.position_of(
                            #object_index.object_index_in_object_container(),
                        )?;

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
        let number_of_components_literal = number_of_components_literal(&self.generic_types);
        let container_definitions = container_definitions(&self.generic_types);
        let (container_iter_zips, zip_pattern) =
            zipped_iter_and_pattern(&self.generic_types, false);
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

                #container_iter_zips.map(move |#zip_pattern| (#component_enumeration))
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
