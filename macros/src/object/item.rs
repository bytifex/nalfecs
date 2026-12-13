use proc_macro2::TokenStream;
use quote::{format_ident, quote};

/// The struct `#[nalfecs::object]` is applied to. Each field is a component.
pub struct Item(syn::ItemStruct);

impl syn::parse::Parse for Item {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let span = input.span();
        let item_struct: syn::ItemStruct = input.parse()?;

        if let Some(lifetime) = item_struct.generics.lifetimes().next() {
            return Err(syn::Error::new_spanned(
                lifetime,
                "objects cannot have lifetime parameters: components must be 'static",
            ));
        }

        match &item_struct.fields {
            syn::Fields::Named(fields) if fields.named.is_empty() => Err(syn::Error::new(
                span,
                "expected at least one field (component)",
            )),
            syn::Fields::Named(_) => Ok(Item(item_struct)),
            _ => Err(syn::Error::new(span, "expected struct with named fields")),
        }
    }
}

impl Item {
    /// The struct itself, its object container, and the trait implementations
    /// connecting them to nalfecs.
    pub fn to_tokens(&self, krate: &TokenStream, container_name: &syn::Ident) -> TokenStream {
        let item = &self.0;
        let item_name = &item.ident;
        // The container is as visible as the objects it stores.
        let vis = &item.vis;

        // For each component: the field of the object, the field of the
        // container storing it, its type, and its id (its position).
        let fields: Vec<&syn::Ident> = item
            .fields
            .iter()
            .map(|field| field.ident.as_ref().expect("checked when parsing"))
            .collect();
        // `format_ident!` drops the `r#` of raw identifiers.
        let containers: Vec<syn::Ident> = fields
            .iter()
            .map(|field| format_ident!("{}_container", field))
            .collect();
        let types: Vec<&syn::Type> = item.fields.iter().map(|field| &field.ty).collect();
        let ids = 0..fields.len() as u16;

        // The container has the generic parameters of the object:
        // `Bx<T>` is stored in `BoxContainer<T>`.
        // `generics` prints the parameters as declared, defaults included,
        // which impls cannot have: they use `impl_generics`.
        let generics = &item.generics;
        let (impl_generics, type_generics, where_clause) = item.generics.split_for_impl();
        let item_type = quote! { #item_name #type_generics };
        let container_type = quote! { #container_name #type_generics };

        // Connecting them to nalfecs needs components that can be identified
        // (`'static`) and shared between threads.
        let mut bounded = item.generics.clone();
        bounded
            .make_where_clause()
            .predicates
            .extend(types.iter().map(|ty| -> syn::WherePredicate {
                syn::parse_quote! { #ty: 'static + ::core::marker::Send + ::core::marker::Sync }
            }));
        let (bounded_impl_generics, _, bounded_where_clause) = bounded.split_for_impl();

        // The same, with the lifetime of the locks.
        let mut locked_generics = bounded.clone();
        locked_generics.params.insert(0, syn::parse_quote! { 'a });
        let (locked_impl_generics, locked_type_generics, locked_where_clause) =
            locked_generics.split_for_impl();

        // The generated code's own variables. The prefix keeps the calling
        // crate's constants and unit structs (like a `const index`) from
        // turning them into patterns; mixed-site hygiene keeps them apart from
        // its variables.
        let [
            container,
            token,
            mode,
            index,
            object,
            operation,
            position,
            removed,
            locked,
            id,
            access,
            exists,
        ] = [
            "container",
            "token",
            "mode",
            "index",
            "object",
            "operation",
            "position",
            "removed",
            "locked",
            "id",
            "access",
            "exists",
        ]
        .map(|name| {
            syn::Ident::new(
                &format!("__nalfecs_{name}"),
                proc_macro2::Span::mixed_site(),
            )
        });

        // Paths used by the generated code, which must not depend on the
        // names the calling crate defines.
        let private = quote! { #krate::__private };
        let option = quote! { ::core::option::Option };
        let result = quote! { ::core::result::Result };
        let default = quote! { ::core::default::Default };
        let type_id = quote! { ::std::any::TypeId };
        let rw_lock = quote! { #private::parking_lot::RwLock };
        let write_guard = quote! { #private::parking_lot::RwLockWriteGuard };

        // Two components of the same type would be stored in the same place.
        // Without generic parameters, their impls below would conflict. With
        // them, types like `A` and `B` may or may not be the same, so
        // `Container::new` checks the actual types instead.
        let is_generic = item.generics.type_params().next().is_some()
            || item.generics.const_params().next().is_some();
        let unique_component_types = (!is_generic).then(|| {
            quote! {
                const _: () = {
                    trait __NalfecsUniqueComponentType<T> {}
                    struct __NalfecsUniqueComponentTypeChecker;
                    #(impl __NalfecsUniqueComponentType<#types> for __NalfecsUniqueComponentTypeChecker {})*
                };
            }
        });

        quote! {
            #item

            #unique_component_types

            /// Stores objects for a `nalfecs::Container`. They can only be
            /// added and removed through `Container::deferred` and
            /// `Container::deferred_async`.
            #vis struct #container_name #generics #where_clause {
                /// Where each object is stored.
                objects: #private::Sealed<#rw_lock<#private::ObjectPositions>>,
                /// Reserves an index for each added object.
                indices: #private::ObjectIndices,
                /// Adds and removes waiting for the end of their scope.
                pending: #private::PendingQueue<#item_type>,
                #(#containers: #private::Sealed<#rw_lock<#krate::ComponentContainer<#types>>>,)*
            }

            // Not derived: that would require the generic parameters to
            // implement `Default`.
            impl #impl_generics #default for #container_type #where_clause {
                fn default() -> Self {
                    Self {
                        objects: #default::default(),
                        indices: #default::default(),
                        pending: #default::default(),
                        #(#containers: #default::default(),)*
                    }
                }
            }

            impl #impl_generics #container_type #where_clause {
                pub fn new() -> Self {
                    #default::default()
                }
            }

            impl #bounded_impl_generics #krate::Object for #item_type #bounded_where_clause {
                type Container = #container_type;
            }

            // Everything here locks or changes the container, which needs a
            // token only nalfecs can create.
            const _: () = {
                /// Every lock of the container, held while queued operations
                /// are applied.
                struct __NalfecsLocked #locked_impl_generics #locked_where_clause {
                    objects: #write_guard<'a, #private::ObjectPositions>,
                    #(#containers: #write_guard<'a, #krate::ComponentContainer<#types>>,)*
                }

                impl #locked_impl_generics __NalfecsLocked #locked_type_generics #locked_where_clause {
                    /// The object positions first, then the components in
                    /// field order.
                    fn lock(
                        #container: &'a #container_type,
                        #token: &#private::Token,
                        #mode: #private::LockMode,
                    ) -> #option<Self> {
                        #option::Some(Self {
                            objects: #private::write(#container.objects.get(#token), #mode)?,
                            #(#containers: #private::write(#container.#containers.get(#token), #mode)?,)*
                        })
                    }

                    /// Applies the queued operations in order. Returns the
                    /// removed objects, to be dropped once the locks are
                    /// released.
                    fn apply(
                        &mut self,
                        #container: &#container_type,
                        #token: &#private::Token,
                    ) -> ::std::vec::Vec<#item_type> {
                        let mut #removed = ::std::vec::Vec::new();
                        #container.pending.drain(#token, |#operation| match #operation {
                            #private::PendingOperation::Add(#index, #object) => {
                                // Every component goes to the same position.
                                self.objects.__push(#token, #index);
                                #(self.#containers.__push(#token, #object.#fields);)*
                            }
                            #private::PendingOperation::Remove(#index) => {
                                if let #option::Some(#position) = self.objects.__swap_remove(#token, #index) {
                                    #container.indices.release(#token, #index);
                                    #removed.push(#item_name {
                                        #(#fields: self.#containers.__swap_remove(#token, #position),)*
                                    });
                                }
                            }
                        });
                        #removed
                    }
                }

                impl #bounded_impl_generics #krate::ObjectContainer for #container_type #bounded_where_clause {
                    fn component_type_ids(&self) -> ::std::vec::Vec<#type_id> {
                        ::std::vec![#(#type_id::of::<#types>(),)*]
                    }

                    fn objects(&self, #token: &#private::Token) -> &#rw_lock<#private::ObjectPositions> {
                        self.objects.get(#token)
                    }

                    fn lock_component(
                        &self,
                        #token: &#private::Token,
                        #id: #private::ComponentContainerId,
                        #access: #private::ComponentAccessType,
                        #mode: #private::LockMode,
                    ) -> #option<#private::ComponentContainerGuard<'_>> {
                        match #id {
                            #(#ids => #private::ComponentContainerGuard::lock(self.#containers.get(#token), #access, #mode),)*
                            _ => ::core::unreachable!("component container {} does not exist", #id),
                        }
                    }

                    fn apply_pending(
                        &self,
                        #token: &#private::Token,
                        #mode: #private::LockMode,
                    ) -> #result<(), #krate::WouldBlock> {
                        if self.pending.is_empty() {
                            return #result::Ok(());
                        }
                        let mut #locked = __NalfecsLocked::lock(self, #token, #mode).ok_or(#krate::WouldBlock)?;
                        let #removed = #locked.apply(self, #token);
                        // Their destructors run without holding the locks.
                        ::core::mem::drop(#locked);
                        ::core::mem::drop(#removed);
                        #result::Ok(())
                    }
                }

                impl #bounded_impl_generics #krate::ObjectContainerFor<#item_type> for #container_type #bounded_where_clause {
                    fn add_object_deferred(
                        &self,
                        #token: &#private::Token,
                        #object: #item_type,
                    ) -> #krate::ObjectIndexInObjectContainer {
                        let #index = self.indices.reserve(#token);
                        self.pending.push(#token, #private::PendingOperation::Add(#index, #object));
                        #index
                    }

                    fn remove_object_deferred(
                        &self,
                        #token: &#private::Token,
                        #index: #krate::ObjectIndexInObjectContainer,
                    ) -> bool {
                        let #exists = self.indices.is_in_use(#index);
                        if #exists {
                            self.pending.push(#token, #private::PendingOperation::Remove(#index));
                        }
                        #exists
                    }
                }
            };
        }
    }
}
