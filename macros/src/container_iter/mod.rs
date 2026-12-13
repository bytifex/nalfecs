//! `type_descriptors!`, `container_iter!`, `container_get!` and
//! `object_container_iter!`.
//!
//! Their own local variables are prefixed with `__nalfecs_` and have
//! mixed-site hygiene: they can neither shadow nor be shadowed by the
//! caller's variables, and the prefix keeps the caller's constants and unit
//! structs (which hygiene does not separate) from turning them into
//! patterns.

mod access_type;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::quote;
use syn::{
    Expr, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::container_iter::access_type::AccessType;

/// `type_descriptors!(<A, mut B, ?C>)`: the component accesses of a view,
/// for `Container::view_descriptor`.
pub fn type_descriptors(input: TokenStream) -> TokenStream {
    let components = syn::parse_macro_input!(input as Components);

    let krate = crate::crate_path::nalfecs();
    let accesses = components.0.iter().map(|access| {
        let ty = &access.ty;
        let access_kind = if access.mutable {
            quote! { mutable }
        } else {
            quote! { immutable }
        };
        let optional = access.optional.then(|| quote! { .optional() });
        quote! { #krate::ComponentAccess::#access_kind::<#ty>() #optional }
    });

    quote! { &[#(#accesses),*] }.into()
}

/// `container_iter!(<A, mut B>, &mut view)`: every object in the view, as
/// `(ObjectIndex, &A, &mut B)`.
pub fn container_iter(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as Input);
    let [view_expr] = match input.arguments("container_iter!(<A, mut B>, &mut view)") {
        Ok(arguments) => arguments,
        Err(error) => return error.into_compile_error().into(),
    };
    let components = &input.components;

    let krate = crate::crate_path::nalfecs();
    let [view, object_container_view, object_container_index, index] = locals([
        "view",
        "object_container_view",
        "object_container_index",
        "index",
    ]);
    let check_count = components.check_count(&view);
    let split = components.split(&object_container_view);
    let (zipped, pattern) = components.zip(&krate, Some(&index));
    let names = components.names();

    quote! {
        {
            let #view: &mut #krate::ComponentView<'_> = #view_expr;
            #check_count
            #view.object_container_views_mut().flat_map(|#object_container_view| {
                let #object_container_index = #object_container_view.object_container_index();
                #split
                #zipped.map(move |#pattern| {
                    (#krate::ObjectIndex::new(#object_container_index, *#index), #names)
                })
            })
        }
    }
    .into()
}

/// `container_get!(<A, mut B>, &mut view, object_index)`: the components of
/// one object, as `Option<(&A, &mut B)>`.
pub fn container_get(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as Input);
    let [view_expr, object_index_expr] =
        match input.arguments("container_get!(<A, mut B>, &mut view, object_index)") {
            Ok(arguments) => arguments,
            Err(error) => return error.into_compile_error().into(),
        };
    let components = &input.components;

    let krate = crate::crate_path::nalfecs();
    let [
        view,
        object_index,
        object_container_view,
        containers,
        position,
    ] = locals([
        "view",
        "object_index",
        "object_container_view",
        "containers",
        "position",
    ]);
    let check_count = components.check_count(&view);
    let split = components.split(&object_container_view);
    let gets = components.gets(&position);

    quote! {
        {
            let #view: &mut #krate::ComponentView<'_> = #view_expr;
            let #object_index: #krate::ObjectIndex = #object_index_expr;
            #check_count
            #view
                .object_container_view_mut(#object_index.object_container_index())
                .and_then(|#object_container_view| {
                    #split
                    let #position = #containers.position_of(#object_index.object_index_in_object_container())?;
                    ::core::option::Option::Some((#gets))
                })
        }
    }
    .into()
}

/// `object_container_iter!(<A, mut B>, object_container_view)`: every object
/// of one object container, as `(&A, &mut B)`.
pub fn object_container_iter(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as Input);
    let [object_container_view_expr] =
        match input.arguments("object_container_iter!(<A, mut B>, object_container_view)") {
            Ok(arguments) => arguments,
            Err(error) => return error.into_compile_error().into(),
        };
    let components = &input.components;

    let krate = crate::crate_path::nalfecs();
    let [object_container_view] = locals(["object_container_view"]);
    let check_count = components.check_count(&object_container_view);
    let split = components.split(&object_container_view);
    let (zipped, pattern) = components.zip(&krate, None);
    let names = components.names();

    quote! {
        {
            let #object_container_view: &mut #krate::ObjectContainerView<'_> = #object_container_view_expr;
            #check_count
            #split
            #zipped.map(move |#pattern| (#names))
        }
    }
    .into()
}

/// `<A, mut B>, argument, ...`
struct Input {
    components: Components,
    arguments: Punctuated<Expr, Token![,]>,
}

impl Parse for Input {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let components = input.parse()?;
        input.parse::<Token![,]>()?;
        let arguments = Punctuated::parse_terminated(input)?;

        Ok(Self {
            components,
            arguments,
        })
    }
}

/// `<A, mut B>`, with an optional trailing comma.
impl Parse for Components {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let open = input.parse::<Token![<]>()?;
        let mut components = Vec::new();
        while !input.peek(Token![>]) {
            components.push(input.parse()?);

            // After a type: another one, or the end of the list.
            let lookahead = input.lookahead1();
            if lookahead.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            } else if !lookahead.peek(Token![>]) {
                return Err(lookahead.error());
            }
        }
        input.parse::<Token![>]>()?;

        if components.is_empty() {
            return Err(syn::Error::new(
                open.span,
                "expected at least one component type, like `<A, mut B>`",
            ));
        }
        Ok(Self(components))
    }
}

impl Input {
    /// The `N` arguments after the component types.
    fn arguments<const N: usize>(&self, usage: &str) -> syn::Result<[&Expr; N]> {
        let arguments: Vec<&Expr> = self.arguments.iter().collect();
        arguments
            .try_into()
            .map_err(|_| syn::Error::new(Span::call_site(), format!("expected `{usage}`")))
    }
}

/// The component types of a macro call, like `<A, mut B>`, and the code
/// handling them. Component `i` is taken from the local `container_i` and
/// bound to the local `component_i`.
struct Components(Vec<AccessType>);

impl Components {
    /// Panics if the view was made for a different number of components.
    fn check_count(&self, view: &syn::Ident) -> TokenStream2 {
        let count = self.0.len();
        quote! {
            ::core::assert_eq!(
                #view.number_of_components(),
                #count,
                "number of components do not match with view descriptor",
            );
        }
    }

    /// Takes the component containers out of `object_container_view`,
    /// through the local `containers` (which also has the object indices):
    ///
    /// ```text
    /// let mut containers = object_container_view.split();
    /// let container_0 = containers.next_immutable::<A>();
    /// let container_1 = containers.next_mutable::<B>();
    /// ```
    fn split(&self, object_container_view: &syn::Ident) -> TokenStream2 {
        let [containers] = locals(["containers"]);
        let takes = self.0.iter().enumerate().map(|(i, access)| {
            let container = indexed_local("container", i);
            let ty = &access.ty;
            let next = match (access.optional, access.mutable) {
                (false, false) => quote! { next_immutable },
                (false, true) => quote! { next_mutable },
                (true, false) => quote! { next_optional_immutable },
                (true, true) => quote! { next_optional_mutable },
            };
            quote! { let #container = #containers.#next::<#ty>(); }
        });
        quote! {
            let mut #containers = #object_container_view.split();
            #(#takes)*
        }
    }

    /// Zips the components, optionally preceded by the object indices.
    /// Returns the iterator and the pattern of its items:
    ///
    /// ```text
    /// containers.object_indices().iter().zip(container_0.iter().zip(container_1.iter_mut()))
    /// (index, (component_0, component_1))
    /// ```
    fn zip(
        &self,
        krate: &TokenStream2,
        index: Option<&syn::Ident>,
    ) -> (TokenStream2, TokenStream2) {
        let [containers] = locals(["containers"]);
        let indices = index.map(|index| {
            (
                quote! { #containers.object_indices().iter() },
                quote! { #index },
            )
        });
        let components = self.0.iter().enumerate().map(|(i, access)| {
            let container = indexed_local("container", i);
            let component = indexed_local("component", i);
            let iter = if access.mutable {
                quote! { iter_mut }
            } else {
                quote! { iter }
            };
            let iterator = if access.optional {
                // `Option<&A>` for every object, `None` if the object type
                // does not have the component.
                let [present] = locals(["present"]);
                quote! {
                    #krate::__private::OptionalComponents::new(
                        #container.map(|#present| #present.#iter()),
                        #containers.object_indices().len(),
                    )
                }
            } else {
                quote! { #container.#iter() }
            };
            (iterator, quote! { #component })
        });

        indices
            .into_iter()
            .chain(components)
            .rev()
            .reduce(|(zipped, pattern), (iterator, name)| {
                (
                    quote! { #iterator.zip(#zipped) },
                    quote! { (#name, #pattern) },
                )
            })
            .expect("there is at least one component")
    }

    /// `component_0, component_1,`
    fn names(&self) -> TokenStream2 {
        let names = (0..self.0.len()).map(|i| indexed_local("component", i));
        quote! { #(#names,)* }
    }

    /// `container_0.get(position)?, container_1.get_mut(position)?,`, and
    /// `container_2.and_then(|present| present.get(position)),` for an
    /// optional component.
    fn gets(&self, position: &syn::Ident) -> TokenStream2 {
        let gets = self.0.iter().enumerate().map(|(i, access)| {
            let container = indexed_local("container", i);
            let get = if access.mutable {
                quote! { get_mut }
            } else {
                quote! { get }
            };
            if access.optional {
                let [present] = locals(["present"]);
                quote! { #container.and_then(|#present| #present.#get(#position)) }
            } else {
                quote! { #container.#get(#position)? }
            }
        });
        quote! { #(#gets,)* }
    }
}

/// The generated code's own variables (see the module documentation).
fn locals<const N: usize>(names: [&str; N]) -> [syn::Ident; N] {
    names.map(local)
}

fn indexed_local(prefix: &str, index: usize) -> syn::Ident {
    local(&format!("{prefix}_{index}"))
}

fn local(name: &str) -> syn::Ident {
    syn::Ident::new(&format!("__nalfecs_{name}"), Span::mixed_site())
}
