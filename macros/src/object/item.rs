use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};

use crate::object::container_field_definitions::ContainerFieldDefinitions;

type ContainerField<'a> = (syn::Ident, &'a syn::Ident, &'a syn::Type);

pub struct Item(syn::ItemStruct);

impl syn::parse::Parse for Item {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let span = input.span();

        let item_struct: syn::ItemStruct = input.parse()?;

        match &item_struct.fields {
            syn::Fields::Named(fields) if fields.named.is_empty() => {
                return Err(syn::Error::new(
                    span,
                    "expected at least one field (component)",
                ));
            }
            syn::Fields::Named(_) => {}
            _ => return Err(syn::Error::new(span, "expected struct with named fields")),
        }

        Ok(Item(item_struct))
    }
}

impl Item {
    fn index_lit(index: usize) -> syn::LitInt {
        syn::LitInt::new(&index.to_string(), Span::call_site())
    }

    fn type_id_tokens(ty: &syn::Type) -> proc_macro2::TokenStream {
        quote! {
            ::std::any::TypeId::of::<#ty>()
        }
    }

    fn view_descriptor_component_access_checks(
        container_fields: &[ContainerField<'_>],
    ) -> proc_macro2::TokenStream {
        container_fields
            .iter()
            .enumerate()
            .map(|(index, (_container_field_ident, _field_ident, ty))| {
                let index_lit = Self::index_lit(index);
                let type_id = Self::type_id_tokens(ty);

                quote! {
                    if *type_id == #type_id {
                        return ::core::option::Option::Some((#index_lit, component_access));
                    }
                }
            })
            .collect()
    }

    /// Match arms locking one component container. With `try_lock`, a busy
    /// lock makes the enclosing function return `Err(WouldBlock)`.
    fn iter_views_for_match_cases(
        krate: &TokenStream,
        container_fields: &[ContainerField<'_>],
        try_lock: bool,
    ) -> proc_macro2::TokenStream {
        container_fields
            .iter()
            .enumerate()
            .map(|(index, (container_field_ident, _field_ident, ty))| {
                let index_literal = Self::index_lit(index);
                let type_id = Self::type_id_tokens(ty);

                let (mutable, immutable) = if try_lock {
                    (
                        quote! {
                            #krate::__private::ComponentContainerGuard::try_mutable(self.#container_field_ident.get(token))
                                .ok_or(#krate::WouldBlock)?
                        },
                        quote! {
                            #krate::__private::ComponentContainerGuard::try_immutable(self.#container_field_ident.get(token))
                                .ok_or(#krate::WouldBlock)?
                        },
                    )
                } else {
                    (
                        quote! { #krate::__private::ComponentContainerGuard::mutable(self.#container_field_ident.get(token)) },
                        quote! { #krate::__private::ComponentContainerGuard::immutable(self.#container_field_ident.get(token)) },
                    )
                };

                quote! {
                    #index_literal => ::core::option::Option::Some((
                        #type_id,
                        if ::core::matches!(access_type, #krate::__private::ComponentAccessType::Mutable) {
                            #mutable
                        } else {
                            #immutable
                        },
                    )),
                }
            })
            .collect()
    }

    fn semantic_duplicate_component_type_check(
        container_fields: &[ContainerField<'_>],
    ) -> proc_macro2::TokenStream {
        let uniqueness_impls: proc_macro2::TokenStream = container_fields
            .iter()
            .map(|(_container_field_ident, _field_ident, ty)| {
                quote! {
                    impl __NalfecsUniqueComponentType<#ty> for __NalfecsUniqueComponentTypeChecker {}
                }
            })
            .collect();

        quote! {
            const _: () = {
                trait __NalfecsUniqueComponentType<T> {}
                struct __NalfecsUniqueComponentTypeChecker;

                #uniqueness_impls
            };
        }
    }

    /// A struct holding the gate and every component container write-locked,
    /// with methods to insert and take whole objects. Generated inside the
    /// hidden `const _` block.
    fn locked_components(
        krate: &TokenStream,
        container_fields: &[ContainerField<'_>],
        item_name: &syn::Ident,
    ) -> proc_macro2::TokenStream {
        // Mixed-site hygiene: the fields of the object are bound as locals in
        // `take`, and must not shadow these whatever they are called.
        let token = syn::Ident::new("token", Span::mixed_site());
        let component_index = syn::Ident::new("component_index", Span::mixed_site());
        let index = syn::Ident::new("index", Span::mixed_site());
        let object = syn::Ident::new("object", Span::mixed_site());

        let guard_fields = container_fields
            .iter()
            .map(|(container_field_ident, _, ty)| {
                quote! {
                    #container_field_ident: #krate::__private::parking_lot::RwLockWriteGuard<
                        'a,
                        #krate::ComponentContainer<#ty>
                    >,
                }
            });

        let inserts = container_fields
            .iter()
            .map(|(container_field_ident, field_ident, _)| {
                quote! {
                    self.#container_field_ident.__insert(
                        #token,
                        #component_index,
                        #object.#field_ident,
                    );
                }
            });

        // The first component tells whether the object exists; the others must
        // agree because they are always inserted and removed together.
        let takes = container_fields.iter().enumerate().map(
            |(index, (container_field_ident, field_ident, _))| {
                if index == 0 {
                    quote! {
                        let #field_ident = self
                            .#container_field_ident
                            .__remove(#token, #component_index)?;
                    }
                } else {
                    quote! {
                        let #field_ident = self
                            .#container_field_ident
                            .__remove(#token, #component_index)
                            .expect("component containers are out of sync");
                    }
                }
            },
        );

        let field_idents = container_fields
            .iter()
            .map(|(_, field_ident, _)| field_ident);

        quote! {
            struct __NalfecsLocked<'a> {
                // Declared first so it is released first.
                _gate: #krate::__private::parking_lot::RwLockWriteGuard<'a, ()>,
                #(#guard_fields)*
            }

            impl __NalfecsLocked<'_> {
                fn insert(
                    &mut self,
                    #token: &#krate::__private::Token,
                    #index: #krate::ObjectIndexInObjectContainer,
                    #object: #item_name,
                ) {
                    let #component_index = #krate::ComponentIndex::from(#index);
                    #(#inserts)*
                }

                fn take(
                    &mut self,
                    #token: &#krate::__private::Token,
                    #index: #krate::ObjectIndexInObjectContainer,
                ) -> ::core::option::Option<#item_name> {
                    let #component_index = #krate::ComponentIndex::from(#index);
                    #(#takes)*
                    ::core::option::Option::Some(#item_name { #(#field_idents,)* })
                }
            }
        }
    }

    pub fn to_tokens(
        &self,
        tokens: &mut proc_macro2::TokenStream,
        krate: &TokenStream,
        container_name: &syn::Ident,
    ) {
        let item_struct = &self.0;
        let item_name = &item_struct.ident;
        // The container is as visible as the object it stores.
        let vis = &item_struct.vis;

        let container_fields = item_struct
            .fields
            .iter()
            .map(|field| {
                let field_ident = field
                    .ident
                    .as_ref()
                    .expect("only structs with named fields are allowed");

                // `format_ident!` drops the `r#` of raw identifiers.
                let container_field_ident = format_ident!("{}_container", field_ident);

                (container_field_ident, field_ident, &field.ty)
            })
            .collect::<Vec<ContainerField<'_>>>();

        let container_field_definitions = ContainerFieldDefinitions(krate, &container_fields);
        let container_field_idents = container_fields
            .iter()
            .map(|(container_field_ident, _, _)| container_field_ident)
            .collect::<Vec<_>>();

        let container_type_ids = container_fields
            .iter()
            .map(|(_container_field_ident, _field_ident, ty)| Self::type_id_tokens(ty))
            .collect::<syn::punctuated::Punctuated<proc_macro2::TokenStream, syn::Token![,]>>();
        let item_field_count = Self::index_lit(container_fields.len());

        let view_descriptor_component_access_checks =
            Self::view_descriptor_component_access_checks(&container_fields);

        let iter_views_for_match_cases =
            Self::iter_views_for_match_cases(krate, &container_fields, false);
        let try_iter_views_for_match_cases =
            Self::iter_views_for_match_cases(krate, &container_fields, true);
        let semantic_duplicate_component_type_check =
            Self::semantic_duplicate_component_type_check(&container_fields);

        let locked_components = Self::locked_components(krate, &container_fields, item_name);

        tokens.extend(quote! {
            #item_struct
            #semantic_duplicate_component_type_check

            /// Objects can only be added and removed through
            /// `nalfecs::Container::deferred` / `deferred_async`.
            ///
            /// # Locking
            ///
            /// - `indices` and `pending` are never held while waiting for another
            ///   lock, so they can be taken anywhere. Applying holds `pending`
            ///   for the whole batch and takes `indices` inside it; queuing takes
            ///   them one after the other, never in the opposite order.
            /// - `gate`: applying queued operations holds it exclusively,
            ///   together with every component lock, so it is atomic to views.
            ///   Views hold it shared while they acquire their component locks,
            ///   in ascending field order.
            /// - Queuing only touches `indices` and `pending`, so it never
            ///   waits for a view.
            #[derive(::core::default::Default)]
            #vis struct #container_name {
                gate: #krate::__private::Sealed<#krate::__private::parking_lot::RwLock<()>>,
                indices: #krate::__private::ObjectIndices,
                pending: #krate::__private::PendingQueue<#item_name>,
                #container_field_definitions
            }

            impl #container_name {
                pub const fn component_type_ids() -> &'static [::std::any::TypeId] {
                    static TYPE_IDS: [::std::any::TypeId; #item_field_count] = [
                        #container_type_ids
                    ];

                    &TYPE_IDS
                }

                pub fn new() -> Self {
                    ::core::default::Default::default()
                }
            }

            // Everything that changes which objects exist lives in this block,
            // so user code cannot name it, and needs a token only nalfecs can
            // create.
            const _: () = {
                #locked_components

                fn lock_components<'a>(
                    container: &'a #container_name,
                    token: &#krate::__private::Token,
                ) -> __NalfecsLocked<'a> {
                    // The gate first, then the components in field order.
                    __NalfecsLocked {
                        _gate: container.gate.get(token).write(),
                        #(#container_field_idents: container.#container_field_idents.get(token).write(),)*
                    }
                }

                fn try_lock_components<'a>(
                    container: &'a #container_name,
                    token: &#krate::__private::Token,
                ) -> ::core::option::Option<__NalfecsLocked<'a>> {
                    ::core::option::Option::Some(__NalfecsLocked {
                        _gate: container.gate.get(token).try_write()?,
                        #(#container_field_idents: container.#container_field_idents.get(token).try_write()?,)*
                    })
                }

                /// Returns the removed objects so they can be dropped after the
                /// locks are released.
                fn apply_pending(
                    container: &#container_name,
                    locked: &mut __NalfecsLocked<'_>,
                    token: &#krate::__private::Token,
                ) -> ::std::vec::Vec<#item_name> {
                    let mut removed = ::std::vec::Vec::new();

                    container.pending.drain(token, |operation| {
                        match operation {
                            #krate::__private::PendingOperation::Add(index, object) => {
                                locked.insert(token, index, object);
                            }
                            #krate::__private::PendingOperation::Remove(index) => {
                                if let ::core::option::Option::Some(object) = locked.take(token, index) {
                                    container.indices.release(token, index);
                                    removed.push(object);
                                }
                            }
                        }
                    });

                    removed
                }

                impl #krate::ObjectContainer for #container_name {
                    fn view_descriptor(
                        &self,
                        _token: &#krate::__private::Token,
                        component_accesses: &[#krate::ComponentAccess],
                    ) -> ::core::option::Option<#krate::__private::ComponentViewDescriptorForObjectContainer> {
                        let component_indices = component_accesses
                            .iter()
                            .map(|component_access| {
                                let (type_id, component_access) = match component_access {
                                    #krate::ComponentAccess::Immutable(type_id) => {
                                        (type_id, #krate::__private::ComponentAccessType::Immutable)
                                    }
                                    #krate::ComponentAccess::Mutable(type_id) => {
                                        (type_id, #krate::__private::ComponentAccessType::Mutable)
                                    }
                                };

                                #view_descriptor_component_access_checks
                                ::core::option::Option::None
                            })
                            .collect::<::core::option::Option<_>>()?;

                        ::core::option::Option::Some(#krate::__private::ComponentViewDescriptorForObjectContainer::new::<Self>(component_indices))
                    }

                    fn iter_views_for(
                        &self,
                        token: &#krate::__private::Token,
                        desc: &#krate::__private::ComponentViewDescriptorForObjectContainer,
                    ) -> ::core::option::Option<#krate::ComponentViewIterator<'_>> {
                        #krate::__private::assert_can_block_on_locks("locking a component view");

                        if desc.object_container_type_id() != ::std::any::TypeId::of::<Self>() {
                            return ::core::option::Option::None;
                        }

                        // Shared, so views do not block each other here; only
                        // applying queued operations holds them off.
                        let _gate = self.gate.get(token).read();

                        // Concurrent views may be acquiring at the same time, so
                        // all of them lock in the same order (ascending field
                        // index) to avoid deadlocking each other.
                        let accesses = desc.component_container_accesses();
                        let mut component_containers = ::std::vec::Vec::with_capacity(accesses.len());
                        component_containers.resize_with(accesses.len(), || ::core::option::Option::None);

                        for &position in desc.lock_order() {
                            let (component_container_id, access_type) = &accesses[position];
                            component_containers[position] = match component_container_id {
                                #iter_views_for_match_cases
                                _ => return ::core::option::Option::None,
                            };
                        }

                        ::core::option::Option::Some(#krate::ComponentViewIterator::new(
                            token,
                            component_containers
                                .into_iter()
                                .map(|component_container| {
                                    component_container.expect("every component container has been locked")
                                })
                                .collect(),
                        ))
                    }

                    fn try_iter_views_for(
                        &self,
                        token: &#krate::__private::Token,
                        desc: &#krate::__private::ComponentViewDescriptorForObjectContainer,
                    ) -> ::core::result::Result<::core::option::Option<#krate::ComponentViewIterator<'_>>, #krate::WouldBlock> {
                        if desc.object_container_type_id() != ::std::any::TypeId::of::<Self>() {
                            return ::core::result::Result::Ok(::core::option::Option::None);
                        }

                        // Nothing here waits, so the lock order does not matter.
                        let _gate = self.gate.get(token).try_read().ok_or(#krate::WouldBlock)?;

                        let component_containers = desc
                            .component_container_accesses()
                            .iter()
                            .map(|(component_container_id, access_type)| {
                                ::core::result::Result::Ok(match component_container_id {
                                    #try_iter_views_for_match_cases
                                    _ => ::core::option::Option::None,
                                })
                            })
                            .collect::<::core::result::Result<::core::option::Option<_>, #krate::WouldBlock>>()?;

                        ::core::result::Result::Ok(component_containers.map(|component_containers| {
                            #krate::ComponentViewIterator::new(token, component_containers)
                        }))
                    }

                    fn has_pending(&self, _token: &#krate::__private::Token) -> bool {
                        !self.pending.is_empty()
                    }

                    fn flush(&self, token: &#krate::__private::Token) {
                        #krate::__private::assert_can_block_on_locks(
                            "ending a `Container::deferred` scope",
                        );

                        let mut locked = lock_components(self, token);
                        let removed = apply_pending(self, &mut locked, token);
                        // Release the locks before running the removed objects'
                        // destructors.
                        ::core::mem::drop(locked);
                        ::core::mem::drop(removed);
                    }

                    fn try_flush(
                        &self,
                        token: &#krate::__private::Token,
                    ) -> ::core::result::Result<(), #krate::WouldBlock> {
                        let mut locked = try_lock_components(self, token).ok_or(#krate::WouldBlock)?;
                        let removed = apply_pending(self, &mut locked, token);
                        ::core::mem::drop(locked);
                        ::core::mem::drop(removed);
                        ::core::result::Result::Ok(())
                    }
                }

                impl #krate::ObjectContainerFor<#item_name> for #container_name {
                    fn add_object_deferred(
                        &self,
                        token: &#krate::__private::Token,
                        object: #item_name,
                    ) -> #krate::ObjectIndexInObjectContainer {
                        let index = self.indices.reserve(token);
                        self.pending
                            .push(token, #krate::__private::PendingOperation::Add(index, object));
                        index
                    }

                    fn remove_object_deferred(
                        &self,
                        token: &#krate::__private::Token,
                        index: #krate::ObjectIndexInObjectContainer,
                    ) -> bool {
                        if !self.indices.is_in_use(index) {
                            return false;
                        }
                        self.pending
                            .push(token, #krate::__private::PendingOperation::Remove(index));
                        true
                    }
                }
            };

            impl #krate::Object for #item_name {
                type Container = #container_name;
            }
        });
    }
}
