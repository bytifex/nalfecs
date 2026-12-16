use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;

/// The struct `#[nalfecs::object]` is applied to. Each field is a component.
pub struct Item {
    /// Without the `#[track_changes]` attributes, which are only for this
    /// macro.
    item: syn::ItemStruct,
    /// For each field, whether it is marked `#[track_changes]`.
    tracked: Vec<bool>,
}

impl syn::parse::Parse for Item {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let span = input.span();
        let mut item_struct: syn::ItemStruct = input.parse()?;
        let tracked = take_track_changes_attributes(&mut item_struct)?;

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
            // Component ids are `u16`s.
            syn::Fields::Named(fields) if fields.named.len() > usize::from(u16::MAX) => Err(
                syn::Error::new(span, "an object can have at most 65535 fields (components)"),
            ),
            syn::Fields::Named(_) => Ok(Item {
                item: item_struct,
                tracked,
            }),
            _ => Err(syn::Error::new(span, "expected struct with named fields")),
        }
    }
}

impl Item {
    /// `BallContainer` for `Ball`, spanned like the struct's name.
    pub fn default_container_name(&self) -> syn::Ident {
        let name = &self.item.ident;
        syn::Ident::new(&format!("{}Container", name.unraw()), name.span())
    }

    /// The struct itself, its object container, and the trait implementations
    /// connecting them to nalfecs.
    pub fn to_tokens(&self, krate: &TokenStream, container_name: &syn::Ident) -> TokenStream {
        let item = &self.item;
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
        let empty_containers = self.tracked.iter().map(|&tracked| {
            if tracked {
                quote! { #krate::__private::Sealed::new(
                    #krate::__private::parking_lot::RwLock::new(#krate::ComponentContainer::tracked()),
                ) }
            } else {
                quote! { ::core::default::Default::default() }
            }
        });
        // At most `u16::MAX` fields, checked when parsing.
        let ids = 0..fields.len() as u16;
        let lock_ids = ids.clone();
        let lock_ids_w = ids.clone();
        let lock_ids_r = ids.clone();
        let written_guards: Vec<syn::Ident> = (0..fields.len())
            .map(|i| {
                syn::Ident::new(
                    &format!("__nalfecs_written_{i}"),
                    proc_macro2::Span::mixed_site(),
                )
            })
            .collect();
        let read_guards: Vec<syn::Ident> = (0..fields.len())
            .map(|i| {
                syn::Ident::new(
                    &format!("__nalfecs_read_{i}"),
                    proc_macro2::Span::mixed_site(),
                )
            })
            .collect();
        let tracked = &self.tracked;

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
            object,
            position,
            removed,
            locked,
            id,
            access,
            tick,
            change_ticks,
            removals,
            publishing,
            requested,
            index,
            tries,
            serial,
            writes,
            panic,
            slots,
            plan,
            objects,
            batch,
            bits,
            type_ids,
            written,
            read,
        ] = [
            "container",
            "token",
            "mode",
            "object",
            "position",
            "removed",
            "locked",
            "id",
            "access",
            "tick",
            "change_ticks",
            "removals",
            "publishing",
            "requested",
            "index",
            "tries",
            "serial",
            "writes",
            "panic",
            "slots",
            "plan",
            "objects",
            "batch",
            "bits",
            "type_ids",
            "written",
            "read",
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
                /// Queued operations, waiting to be applied.
                pending: #private::PendingQueue<#item_type>,
                /// The buffers of the writes and removals of its views, reused.
                write_pool: #private::WritePool,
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
                        write_pool: #default::default(),
                        #(#containers: #empty_containers,)*
                    }
                }
            }

            // Names the container, so that a `Container` holding it can be
            // printed; the objects need not be `Debug`, and printing them
            // would need the locks.
            impl #impl_generics ::core::fmt::Debug for #container_type #where_clause {
                fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                    f.debug_struct(::core::any::type_name::<Self>()).finish_non_exhaustive()
                }
            }

            impl #impl_generics #container_type #where_clause {
                /// An empty container, to hand to `nalfecs::Container::new`.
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
                        #mode: #private::LockMode<'_>,
                    ) -> #option<Self> {
                        #option::Some(Self {
                            objects: #private::write(#container.objects.get(#token), #mode, #private::OBJECTS_LOCK)?,
                            #(#containers: #private::write(
                                #container.#containers.get(#token),
                                #mode,
                                #private::component_lock(#lock_ids),
                            )?,)*
                        })
                    }
                }

                impl #locked_impl_generics #private::LockedObjects<#item_type> for __NalfecsLocked #locked_type_generics #locked_where_clause {
                    fn positions(&mut self) -> &mut #private::ObjectPositions {
                        &mut self.objects
                    }

                    fn push_components(
                        &mut self,
                        #token: &#private::Token,
                        #object: #item_type,
                        #tick: #krate::ChangeTick,
                    ) {
                        #(self.#containers.__push(#token, #object.#fields, #tick);)*
                    }

                    fn swap_remove_components(&mut self, #token: &#private::Token, #position: usize) -> #item_type {
                        #item_name {
                            #(#fields: self.#containers.__swap_remove(#token, #position),)*
                        }
                    }

                    fn with_components(
                        &mut self,
                        #requested: &mut dyn ::core::ops::FnMut(&#private::ObjectPositions, &mut #private::ComponentSlots<'_>),
                    ) {
                        let mut #slots = [#(
                            (
                                #type_id::of::<#types>(),
                                #private::Slot::Mut(&mut *self.#containers as &mut dyn ::core::any::Any),
                            ),
                        )*];
                        #requested(&*self.objects, &mut #slots);
                    }
                }

                impl #bounded_impl_generics #krate::ObjectContainer for #container_type #bounded_where_clause {
                    fn component_type_ids(&self) -> ::std::vec::Vec<#type_id> {
                        ::std::vec![#(#type_id::of::<#types>(),)*]
                    }

                    fn tracked_components(&self) -> ::std::vec::Vec<bool> {
                        ::std::vec![#(#tracked,)*]
                    }

                    fn objects(&self, #token: &#private::Token) -> &#rw_lock<#private::ObjectPositions> {
                        self.objects.get(#token)
                    }

                    fn is_in_use(&self, _: &#private::Token, #index: #krate::ObjectIndexInObjectContainer) -> bool {
                        self.indices.is_in_use(#index)
                    }

                    fn write_pool(&self, _: &#private::Token) -> &#private::WritePool {
                        &self.write_pool
                    }

                    fn has_pending(&self, _: &#private::Token) -> bool {
                        !self.pending.is_empty()
                    }

                    fn applied_batches(&self, _: &#private::Token) -> u64 {
                        self.pending.applied()
                    }

                    fn commit_view(
                        &self,
                        #token: &#private::Token,
                        #writes: &mut dyn ::core::iter::Iterator<Item = #private::WriteBatchBox>,
                        #removals: &mut dyn ::core::iter::Iterator<Item = #krate::ObjectIndexInObjectContainer>,
                    ) {
                        let #type_ids = [#(#type_id::of::<#types>(),)*];
                        self.pending.commit(
                            #token,
                            #writes
                                .map(|#batch| {
                                    // Its component's bit; unknown ones count as
                                    // every component.
                                    let #id = #type_ids
                                        .iter()
                                        .position(|#requested| *#requested == #batch.component_type());
                                    let #bits = #id.map_or(u64::MAX, |#id| #private::component_bit(#id as u16));
                                    #private::PendingOperation::Write(#batch, #bits)
                                })
                                .chain(#removals.map(#private::PendingOperation::Remove)),
                        );
                    }

                    fn commit_bulk(
                        &self,
                        #token: &#private::Token,
                        #writes: ::std::sync::Arc<dyn #krate::BulkUpdate>,
                        #index: #krate::ObjectContainerIndex,
                        #written: u64,
                        #read: u64,
                    ) {
                        self.pending.commit(
                            #token,
                            [#private::PendingOperation::Bulk(#writes, #index, #written, #read)],
                        );
                    }

                    fn pending_summary(&self, _: &#private::Token) -> #private::QueueSummary {
                        self.pending.summary()
                    }

                    fn lock_component(
                        &self,
                        #token: &#private::Token,
                        #id: #private::ComponentContainerId,
                        #access: #private::ComponentAccessType,
                        #mode: #private::LockMode<'_>,
                    ) -> #option<#private::ComponentContainerGuard<'_>> {
                        match #id {
                            #(#ids => #private::ComponentContainerGuard::lock(self.#containers.get(#token), #access, #mode, #id),)*
                            _ => ::core::unreachable!("component container {} does not exist", #id),
                        }
                    }

                    fn apply_pending(
                        &self,
                        #token: &#private::Token,
                        #mode: #private::LockMode<'_>,
                        #change_ticks: &#private::ChangeTicks,
                        #removals: &#private::RemovalSubscribers,
                        #tries: &#private::Tries,
                        #plan: #private::QueueSummary,
                    ) -> #result<bool, #krate::WouldBlock> {
                        if self.pending.is_empty() {
                            return #result::Ok(false);
                        }
                        if !#plan.structural {
                            // Only writes: the object positions for reading,
                            // and only the components they write and read,
                            // in the order views lock them.
                            let #serial = #tries.serialize(#mode);
                            let #objects = #private::read(self.objects.get(#token), #mode, #private::OBJECTS_LOCK)
                                .ok_or(#krate::WouldBlock)?;
                            #(
                                let mut #written_guards = if #plan.written & #private::component_bit(#lock_ids_w) != 0 {
                                    #option::Some(
                                        #private::write(self.#containers.get(#token), #mode, #private::component_lock(#lock_ids_w))
                                            .ok_or(#krate::WouldBlock)?,
                                    )
                                } else {
                                    #option::None
                                };
                                let #read_guards = if #written_guards.is_none()
                                    && #plan.read & #private::component_bit(#lock_ids_r) != 0
                                {
                                    #option::Some(
                                        #private::read(self.#containers.get(#token), #mode, #private::component_lock(#lock_ids_r))
                                            .ok_or(#krate::WouldBlock)?,
                                    )
                                } else {
                                    #option::None
                                };
                            )*
                            // Taken once every lock is held (see `ChangeTick`).
                            let #tick = #change_ticks.next(#token);
                            let mut #slots = [#(
                                (
                                    #type_id::of::<#types>(),
                                    match (&mut #written_guards, &#read_guards) {
                                        (#option::Some(#locked), _) => {
                                            #private::Slot::Mut(&mut **#locked as &mut dyn ::core::any::Any)
                                        }
                                        (#option::None, #option::Some(#locked)) => {
                                            #private::Slot::Shared(&**#locked as &dyn ::core::any::Any)
                                        }
                                        (#option::None, #option::None) => #private::Slot::Empty,
                                    },
                                ),
                            )*];
                            let #removed = self.pending.apply_writes(
                                #token,
                                &#objects,
                                &mut #slots,
                                #tick,
                                #plan,
                                self.write_pool.take_list(),
                            );
                            // Released before the replaced values are dropped.
                            #(::core::mem::drop(#written_guards); ::core::mem::drop(#read_guards);)*
                            ::core::mem::drop(#objects);
                            ::core::mem::drop(#serial);
                            self.write_pool.recycle(#removed.writes);
                            if let #option::Some(#panic) = #removed.panic {
                                ::std::panic::resume_unwind(#panic);
                            }
                            return #result::Ok(true);
                        }
                        // Held until the locks are released (see `Tries`).
                        let #serial = #tries.serialize(#mode);
                        let mut #locked = __NalfecsLocked::lock(self, #token, #mode).ok_or(#krate::WouldBlock)?;
                        // Taken once every lock is held (see `ChangeTick`).
                        let #tick = #change_ticks.next(#token);
                        let #removed = self.pending.apply(
                            #token,
                            &self.indices,
                            &mut #locked,
                            #tick,
                            self.write_pool.take_list(),
                        );
                        // Started under the locks, so that batches are
                        // published in the order they were applied.
                        let #publishing = #removals.start_publishing(#token, !#removed.stored.is_empty());
                        // The subscribers and the destructors run without
                        // holding the locks.
                        ::core::mem::drop(#locked);
                        ::core::mem::drop(#serial);
                        // Published first: a panicking destructor must not
                        // keep the subscribers from receiving the batch.
                        match #publishing {
                            #option::Some(#publishing) => #publishing.publish(#token, #removed.stored),
                            #option::None => self.pending.recycle_removed(#token, #removed.stored),
                        }
                        ::core::mem::drop(#removed.never_stored);
                        // Drops the values the writes replaced, and keeps the
                        // buffers for the next views.
                        self.write_pool.recycle(#removed.writes);
                        if let #option::Some(#panic) = #removed.panic {
                            ::std::panic::resume_unwind(#panic);
                        }
                        #result::Ok(true)
                    }
                }

                impl #bounded_impl_generics #private::ObjectComponents for #item_type #bounded_where_clause {
                    fn component(&self, #requested: #type_id) -> #option<&dyn ::core::any::Any> {
                        #(
                            if #requested == #type_id::of::<#types>() {
                                return #option::Some(&self.#fields);
                            }
                        )*
                        #option::None
                    }
                }

                impl #bounded_impl_generics #krate::ObjectContainerFor<#item_type> for #container_type #bounded_where_clause {
                    fn indices(&self, _: &#private::Token) -> &#private::ObjectIndices {
                        &self.indices
                    }

                    fn pending(&self, _: &#private::Token) -> &#private::PendingQueue<#item_type> {
                        &self.pending
                    }
                }
            };
        }
    }
}

/// Removes the `#[track_changes]` attributes from the fields of `item`, and
/// returns which fields had one.
fn take_track_changes_attributes(item: &mut syn::ItemStruct) -> syn::Result<Vec<bool>> {
    item.fields
        .iter_mut()
        .map(|field| {
            let mut tracked = false;
            let mut error = None;
            field.attrs.retain(|attribute| {
                if !attribute.path().is_ident("track_changes") {
                    return true;
                }
                if attribute.meta.require_path_only().is_err() {
                    error.get_or_insert(syn::Error::new_spanned(
                        attribute,
                        "`#[track_changes]` takes no arguments",
                    ));
                }
                tracked = true;
                false
            });
            match error {
                Some(error) => Err(error),
                None => Ok(tracked),
            }
        })
        .collect()
}
