//! `type_descriptors!`, `component_list!`, `container_iter!`, `container_get!`,
//! `object_container_iter!` and `removed_iter!`.
//!
//! Their own local variables are prefixed with `__nalfecs_` and have
//! mixed-site hygiene: they can neither shadow nor be shadowed by the
//! caller's variables, and the prefix keeps the caller's constants and unit
//! structs (which hygiene does not separate) from turning them into
//! patterns.

mod access_type;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{ToTokens, quote};
use syn::{
    Expr, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::container_iter::access_type::AccessType;

/// `component_list!(<A, mut B, ?C>)`: the type of a view's component list,
/// for naming `ComponentView<'_, L>` and the like.
pub fn component_list(input: TokenStream) -> TokenStream {
    let components = syn::parse_macro_input!(input as Components);
    let krate = crate::crate_path::nalfecs();
    components.list_type(&krate).into()
}

/// `type_descriptors!(<A, mut B, ?C>)`: the component list of a view, for
/// `Container::view_descriptor`.
pub fn type_descriptors(input: TokenStream) -> TokenStream {
    let components = syn::parse_macro_input!(input as Components);

    let krate = crate::crate_path::nalfecs();
    let list = components.list_type(&krate);
    quote! { #krate::ComponentList::<#list>::new() }.into()
}

/// `container_iter!(<A, mut B>, &mut view)`: every object in the view, as
/// `(ObjectIndex, &A, &mut B)`. `container_iter!(<A, mut B>, view_desc,
/// container)` locks the view itself, for the statement.
pub fn container_iter(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as Input);
    let components = &input.components;
    let krate = crate::crate_path::nalfecs();
    let list = components.list_type(&krate);

    let view_expr = match input.arguments.len() {
        1 => input.arguments[0].to_token_stream(),
        2 => {
            let (view_desc, container) = (&input.arguments[0], &input.arguments[1]);
            quote! { &mut #krate::__private::lock_view::<#list>(&#container, &#view_desc) }
        }
        _ => {
            return syn::Error::new(
                Span::call_site(),
                "expected `container_iter!(<A, mut B>, &mut view)` or \
                 `container_iter!(<A, mut B>, view_desc, container)`",
            )
            .into_compile_error()
            .into();
        }
    };

    let [
        view,
        object_container_view,
        object_container_index,
        index,
        since,
        len,
    ] = locals([
        "view",
        "object_container_view",
        "object_container_index",
        "index",
        "since",
        "len",
    ]);
    let split = components.split(&object_container_view);
    let names = components.names();
    let items = components.items(
        &krate,
        Some(&index),
        &since,
        quote! { (#krate::ObjectIndex::new(#object_container_index, *#index), #names) },
    );

    // Bound by `match`, not `let`: temporaries in the view expression (like
    // `&mut container.lock_view(&desc)`, or the view locked from a
    // descriptor) then live as long as the statement using the iterator. The list must be the view's: a different one does
    // not compile.
    let per_part = quote! {
        |#object_container_view| {
            let #object_container_index = #object_container_view.object_container_index();
            let #since = #object_container_view.since();
            #split
            #items
        }
    };
    // `PartsIter` runs `for_each` without closures of the standard library
    // in between, which keeps the loop body inlined, and knows its length;
    // the `filter_map` of `changed` and `added` is faster folded, as
    // `FlatMap` does.
    let iterator = if components.selects_objects() {
        quote! { #view.object_container_views_mut().flat_map(#per_part) }
    } else {
        quote! {{
            let #len = #view.len();
            #krate::__private::parts_iter(#view.object_container_views_mut(), #len, #per_part)
        }}
    };
    quote! {
        match #krate::__private::view_of::<#list>(#view_expr) {
            #view => #iterator,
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
    let selecting = components
        .entries
        .iter()
        .find_map(|access| access.changed)
        .map(|span| (span, "changed"))
        .or(components.added.map(|span| (span, "added")));
    if let Some((span, keyword)) = selecting {
        return syn::Error::new(
            span,
            format!(
                "`{keyword}` selects which objects to iterate: use it in `container_iter!` or \
                 `object_container_iter!`"
            ),
        )
        .into_compile_error()
        .into();
    }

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
    let list = components.list_type(&krate);
    let split = components.split(&object_container_view);
    let gets = components.gets(&position);

    // Bound by `match`, like in `container_iter!`.
    quote! {
        match (
            #krate::__private::view_of::<#list>(#view_expr),
            #krate::__private::object_index(#object_index_expr),
        ) {
            (#view, #object_index) => #view
                .object_container_view_mut(#object_index.object_container_index())
                .and_then(|#object_container_view| {
                    #split
                    let #position = #containers.position_of(#object_index.object_index_in_object_container())?;
                    ::core::option::Option::Some((#gets))
                }),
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
    let [object_container_view, since] = locals(["object_container_view", "since"]);
    let list = components.list_type(&krate);
    let split = components.split(&object_container_view);
    let names = components.names();
    let items = components.items(&krate, None, &since, quote! { (#names) });

    // Bound by `match`, like in `container_iter!`.
    quote! {
        match #krate::__private::part_of::<#list>(#object_container_view_expr) {
            #object_container_view => {
                let #since = #object_container_view.since();
                #split
                #items
            }
        }
    }
    .into()
}

/// `<A, mut B>, argument, ...`
/// `removed_iter!(<A, ?B>, &removed)`: the removed objects that have every
/// non-optional component, as `(ObjectIndex, &A, Option<&B>)`.
pub fn removed_iter(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as Input);
    let [removed_expr] = match input.arguments("removed_iter!(<A, ?B>, &removed)") {
        Ok(arguments) => arguments,
        Err(error) => return error.into_compile_error().into(),
    };
    let components = &input.components;
    if let Some(span) = components.added {
        return syn::Error::new(
            span,
            "`added` selects objects of a view: removed objects are not in one",
        )
        .into_compile_error()
        .into();
    }
    for access in &components.entries {
        let error = if let Some(span) = access.changed {
            Some(syn::Error::new(
                span,
                "`changed` selects objects of a view: removed objects are not in one",
            ))
        } else if access.mutable {
            Some(syn::Error::new_spanned(
                &access.ty,
                "removed objects can only be read: write `A` or `?A`",
            ))
        } else {
            None
        };
        if let Some(error) = error {
            return error.into_compile_error().into();
        }
    }

    let krate = crate::crate_path::nalfecs();
    let [removed] = locals(["removed"]);
    let gets = components.entries.iter().map(|access| {
        let ty = &access.ty;
        let get = quote! { #removed.component::<#ty>() };
        if access.optional {
            get
        } else {
            quote! { #get? }
        }
    });

    quote! {
        #krate::__private::removed_objects(#removed_expr).filter_map(|#removed| {
            ::core::option::Option::Some((#removed.index(), #(#gets,)*))
        })
    }
    .into()
}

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

/// `<A, mut B>`, with an optional trailing comma, and optionally `added`
/// among the entries.
impl Parse for Components {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let open = input.parse::<Token![<]>()?;
        let mut components: Vec<AccessType> = Vec::new();
        let mut added = None;
        while !input.peek(Token![>]) {
            // `added::Type` is a path, not the keyword.
            if input.peek(keyword::added) && !input.peek2(Token![::]) {
                let keyword = input.parse::<keyword::added>()?;
                if added.replace(keyword.span).is_some() {
                    return Err(syn::Error::new(keyword.span, "`added` is listed twice"));
                }
            } else {
                components.push(input.parse()?);
            }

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
        // The same name twice; other names of the same type (aliases) are
        // only found by `Container::view_descriptor`.
        for (position, access) in components.iter().enumerate() {
            let name = access.ty.to_token_stream().to_string();
            if components[..position]
                .iter()
                .any(|earlier| earlier.ty.to_token_stream().to_string() == name)
            {
                return Err(syn::Error::new_spanned(
                    &access.ty,
                    "this component type is already listed: a view locks each component once",
                ));
            }
        }
        Ok(Self {
            entries: components,
            added,
        })
    }
}

mod keyword {
    syn::custom_keyword!(added);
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

/// The entries of a macro call, like `<added, A, mut B>`, and the code
/// handling them. Component `i` is taken from the local `container_i` and
/// bound to the local `component_i`.
struct Components {
    /// The components, in view descriptor order.
    entries: Vec<AccessType>,
    /// `added`: only objects added after the view's `since` tick.
    /// Where it was written, for errors. It is not a component.
    added: Option<proc_macro2::Span>,
}

impl Components {
    /// Panics if the view was made for a different number of components.
    /// The component list type, nested so it can be of any length, like
    /// `(Read<A>, (Write<B>, (OptionalRead<C>, ())))`: `changed A` reads,
    /// `track mut A` writes, and `added` is not in it.
    fn list_type(&self, krate: &TokenStream2) -> TokenStream2 {
        self.entries
            .iter()
            .rev()
            .fold(quote! { () }, |rest, access| {
                let ty = &access.ty;
                let access = match (access.optional, access.mutable) {
                    (false, false) => quote! { Read },
                    (false, true) => quote! { Write },
                    (true, false) => quote! { OptionalRead },
                    (true, true) => quote! { OptionalWrite },
                };
                quote! { (#krate::#access<#ty>, #rest) }
            })
    }

    /// Takes the component containers out of `object_container_view`,
    /// along with the local `containers` (which has the object indices).
    /// Written containers go through `untracked` (which checks that they are
    /// not change-tracked) or `tracked` (which records the writes):
    ///
    /// ```text
    /// let (containers, (container_0, (container_1, ()))) = object_container_view.split();
    /// // `container_1` is a `ComponentContainerMut`, which only reads.
    /// let container_1 = containers.untracked(container_1);
    /// ```
    fn split(&self, object_container_view: &syn::Ident) -> TokenStream2 {
        let [containers, present] = locals(["containers", "present"]);
        let pattern = self
            .entries
            .iter()
            .enumerate()
            .rev()
            .fold(quote! { () }, |rest, (i, _)| {
                let container = indexed_local("container", i);
                quote! { (#container, #rest) }
            });
        let writes = self.entries.iter().enumerate().filter_map(|(i, access)| {
            if !access.mutable {
                return None;
            }
            let container = indexed_local("container", i);
            let through = if access.tracked {
                quote! { tracked }
            } else {
                quote! { untracked }
            };
            Some(if access.optional {
                quote! {
                    let #container = #container.map(|#present| #containers.#through(#present));
                }
            } else {
                quote! { let #container = #containers.#through(#container); }
            })
        });
        quote! {
            let (#containers, #pattern) = #object_container_view.split();
            #(#writes)*
        }
    }

    /// The iterator over the objects: zips the components, optionally
    /// preceded by the object indices, and maps every object to `item`.
    /// `changed` components, and `added`, also zip whether they changed (or
    /// the object was added) after the local `since`, and only objects where
    /// all of them did are kept:
    ///
    /// ```text
    /// containers.object_indices().iter()
    ///     .zip(container_0.iter().zip(container_1.iter_mut()))
    ///     .map(move |(index, (component_0, component_1))| item)
    /// ```
    fn items(
        &self,
        krate: &TokenStream2,
        index: Option<&syn::Ident>,
        since: &syn::Ident,
        item: TokenStream2,
    ) -> TokenStream2 {
        let [containers, present] = locals(["containers", "present"]);
        let mut parts: Vec<(TokenStream2, syn::Ident)> = Vec::new();
        let mut changed_flags = Vec::new();
        if self.added.is_some() {
            let [added] = locals(["added"]);
            parts.push((quote! { #containers.added_since(#since) }, added.clone()));
            changed_flags.push(added);
        }
        if let Some(index) = index {
            parts.push((
                quote! { #containers.object_indices().iter() },
                index.clone(),
            ));
        }
        for (i, access) in self.entries.iter().enumerate() {
            let container = indexed_local("container", i);
            let iterator = match (access.optional, access.tracked, access.mutable) {
                // `Mut`s, which record the writes.
                (false, true, _) => quote! { ::core::iter::IntoIterator::into_iter(#container) },
                (false, false, true) => quote! { #container.iter_mut() },
                (false, false, false) => quote! { #container.iter() },
                // `Option<&A>` for every object, `None` if the object type
                // does not have the component.
                (true, tracked, mutable) => {
                    let iterate = match (tracked, mutable) {
                        (true, _) => quote! { ::core::iter::IntoIterator::into_iter },
                        (false, true) => quote! { |#present| #present.iter_mut() },
                        (false, false) => quote! { |#present| #present.iter() },
                    };
                    quote! {
                        #krate::__private::OptionalComponents::new(
                            #container.map(#iterate),
                            #containers.object_indices().len(),
                        )
                    }
                }
            };
            parts.push((iterator, indexed_local("component", i)));

            if access.changed.is_some() {
                let flag = indexed_local("changed", i);
                parts.push((
                    quote! { #krate::__private::changed_flags(#container, #since) },
                    flag.clone(),
                ));
                changed_flags.push(flag);
            }
        }

        let (zipped, pattern) = parts
            .into_iter()
            .map(|(iterator, name)| (iterator, quote! { #name }))
            .rev()
            .reduce(|(zipped, pattern), (iterator, name)| {
                (
                    quote! { #iterator.zip(#zipped) },
                    quote! { (#name, #pattern) },
                )
            })
            .expect("there is at least one component");

        if changed_flags.is_empty() {
            quote! { #zipped.map(move |#pattern| #item) }
        } else {
            quote! {
                #zipped.filter_map(move |#pattern| {
                    if #(#changed_flags)&&* {
                        ::core::option::Option::Some(#item)
                    } else {
                        ::core::option::Option::None
                    }
                })
            }
        }
    }

    /// Whether `changed` or `added` select the objects: then the items are
    /// filtered.
    fn selects_objects(&self) -> bool {
        self.added.is_some() || self.entries.iter().any(|access| access.changed.is_some())
    }

    /// `component_0, component_1,`
    fn names(&self) -> TokenStream2 {
        let names = (0..self.entries.len()).map(|i| indexed_local("component", i));
        quote! { #(#names,)* }
    }

    /// `container_0.get(position)?, container_1.get_mut(position)?,`, and
    /// `container_2.and_then(|present| present.get(position)),` for an
    /// optional component. A `track mut` component's `get_mut` gives a `Mut`.
    fn gets(&self, position: &syn::Ident) -> TokenStream2 {
        let gets = self.entries.iter().enumerate().map(|(i, access)| {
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
