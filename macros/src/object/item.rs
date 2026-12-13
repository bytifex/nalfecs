use proc_macro2::TokenStream;
use quote::{format_ident, quote};

/// The struct `#[nalfecs::object]` is applied to. Each field is a component.
pub struct Item(syn::ItemStruct);

impl syn::parse::Parse for Item {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let span = input.span();
        let item_struct: syn::ItemStruct = input.parse()?;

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
        let component_count = fields.len();

        // Paths used by the generated code, which must not depend on the
        // names the calling crate defines.
        let private = quote! { #krate::__private };
        let option = quote! { ::core::option::Option };
        let result = quote! { ::core::result::Result };
        let type_id = quote! { ::std::any::TypeId };
        let rw_lock = quote! { #private::parking_lot::RwLock };
        let write_guard = quote! { #private::parking_lot::RwLockWriteGuard };

        quote! {
            #item

            // Two components of the same type would be stored in the same
            // place, so they are rejected: their impls would conflict.
            const _: () = {
                trait __NalfecsUniqueComponentType<T> {}
                struct __NalfecsUniqueComponentTypeChecker;
                #(impl __NalfecsUniqueComponentType<#types> for __NalfecsUniqueComponentTypeChecker {})*
            };

            /// Stores objects for a `nalfecs::Container`. They can only be
            /// added and removed through `Container::deferred` and
            /// `Container::deferred_async`.
            #[derive(::core::default::Default)]
            #vis struct #container_name {
                /// Where each object is stored.
                objects: #private::Sealed<#rw_lock<#private::ObjectPositions>>,
                /// Reserves an index for each added object.
                indices: #private::ObjectIndices,
                /// Adds and removes waiting for the end of their scope.
                pending: #private::PendingQueue<#item_name>,
                #(#containers: #private::Sealed<#rw_lock<#krate::ComponentContainer<#types>>>,)*
            }

            impl #container_name {
                pub fn new() -> Self {
                    ::core::default::Default::default()
                }
            }

            impl #krate::Object for #item_name {
                type Container = #container_name;
            }

            // Everything here locks or changes the container, which needs a
            // token only nalfecs can create.
            const _: () = {
                /// Every lock of the container, held while queued operations
                /// are applied.
                struct __NalfecsLocked<'a> {
                    objects: #write_guard<'a, #private::ObjectPositions>,
                    #(#containers: #write_guard<'a, #krate::ComponentContainer<#types>>,)*
                }

                impl<'a> __NalfecsLocked<'a> {
                    /// The object positions first, then the components in
                    /// field order.
                    fn lock(
                        container: &'a #container_name,
                        token: &#private::Token,
                        mode: #private::LockMode,
                    ) -> #option<Self> {
                        #option::Some(Self {
                            objects: #private::write(container.objects.get(token), mode)?,
                            #(#containers: #private::write(container.#containers.get(token), mode)?,)*
                        })
                    }

                    /// Applies the queued operations in order. Returns the
                    /// removed objects, to be dropped once the locks are
                    /// released.
                    fn apply(
                        &mut self,
                        container: &#container_name,
                        token: &#private::Token,
                    ) -> ::std::vec::Vec<#item_name> {
                        let mut removed = ::std::vec::Vec::new();
                        container.pending.drain(token, |operation| match operation {
                            #private::PendingOperation::Add(index, object) => {
                                // Every component goes to the same position.
                                self.objects.__push(token, index);
                                #(self.#containers.__push(token, object.#fields);)*
                            }
                            #private::PendingOperation::Remove(index) => {
                                if let #option::Some(position) = self.objects.__swap_remove(token, index) {
                                    container.indices.release(token, index);
                                    removed.push(#item_name {
                                        #(#fields: self.#containers.__swap_remove(token, position),)*
                                    });
                                }
                            }
                        });
                        removed
                    }
                }

                impl #krate::ObjectContainer for #container_name {
                    fn component_type_ids(&self) -> &'static [#type_id] {
                        static TYPE_IDS: [#type_id; #component_count] = [#(#type_id::of::<#types>(),)*];
                        &TYPE_IDS
                    }

                    fn objects(&self, token: &#private::Token) -> &#rw_lock<#private::ObjectPositions> {
                        self.objects.get(token)
                    }

                    fn lock_component(
                        &self,
                        token: &#private::Token,
                        id: #private::ComponentContainerId,
                        access: #private::ComponentAccessType,
                        mode: #private::LockMode,
                    ) -> #option<#private::ComponentContainerGuard<'_>> {
                        match id {
                            #(#ids => #private::ComponentContainerGuard::lock(self.#containers.get(token), access, mode),)*
                            _ => ::core::unreachable!("component container {} does not exist", id),
                        }
                    }

                    fn apply_pending(
                        &self,
                        token: &#private::Token,
                        mode: #private::LockMode,
                    ) -> #result<(), #krate::WouldBlock> {
                        if self.pending.is_empty() {
                            return #result::Ok(());
                        }
                        let mut locked = __NalfecsLocked::lock(self, token, mode).ok_or(#krate::WouldBlock)?;
                        let removed = locked.apply(self, token);
                        // Their destructors run without holding the locks.
                        ::core::mem::drop(locked);
                        ::core::mem::drop(removed);
                        #result::Ok(())
                    }
                }

                impl #krate::ObjectContainerFor<#item_name> for #container_name {
                    fn add_object_deferred(
                        &self,
                        token: &#private::Token,
                        object: #item_name,
                    ) -> #krate::ObjectIndexInObjectContainer {
                        let index = self.indices.reserve(token);
                        self.pending.push(token, #private::PendingOperation::Add(index, object));
                        index
                    }

                    fn remove_object_deferred(
                        &self,
                        token: &#private::Token,
                        index: #krate::ObjectIndexInObjectContainer,
                    ) -> bool {
                        let exists = self.indices.is_in_use(index);
                        if exists {
                            self.pending.push(token, #private::PendingOperation::Remove(index));
                        }
                        exists
                    }
                }
            };
        }
    }
}
