use proc_macro2::Span;
use quote::quote;

use crate::object::{
    container_add_calls::ContainerAddCalls, container_field_definitions::ContainerFieldDefinitions,
};

type ContainerField<'a> = (syn::Ident, &'a syn::Ident, &'a syn::Type);

pub struct Item(syn::ItemStruct);

impl syn::parse::Parse for Item {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let span = input.span();

        let item_struct: syn::ItemStruct = input.parse()?;

        if !matches!(item_struct.fields, syn::Fields::Named(_)) {
            return Err(syn::Error::new(span, "expected struct with named fields"));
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

    /// The local of the generated `remove` that holds the removed component of a field.
    ///
    /// A local named after the field itself would shadow the other locals of `remove`, e.g.
    /// `position` for a field called `position`.
    fn removed_component_ident(field_ident: &syn::Ident) -> syn::Ident {
        quote::format_ident!("__nalfecs_removed_{}", field_ident)
    }

    fn container_remove_calls(container_fields: &[ContainerField<'_>]) -> proc_macro2::TokenStream {
        container_fields
            .iter()
            .map(|(container_field_ident, field_ident, _field_type)| {
                let removed_component_ident = Self::removed_component_ident(field_ident);

                quote! {
                    let #removed_component_ident =
                        self.#container_field_ident.write().__swap_remove(position);
                }
            })
            .collect()
    }

    fn object_builder_fields(container_fields: &[ContainerField<'_>]) -> proc_macro2::TokenStream {
        container_fields
            .iter()
            .map(|(_container_field_ident, field_ident, _field_type)| {
                let removed_component_ident = Self::removed_component_ident(field_ident);

                quote! {
                    #field_ident: #removed_component_ident,
                }
            })
            .collect()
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
                        return Some((#index_lit, component_access));
                    }
                }
            })
            .collect()
    }

    fn iter_views_for_match_cases(
        container_fields: &[ContainerField<'_>],
    ) -> proc_macro2::TokenStream {
        container_fields
            .iter()
            .enumerate()
            .map(|(index, (container_field_ident, _field_ident, ty))| {
                let index_literal = Self::index_lit(index);
                let type_id = Self::type_id_tokens(ty);

                quote! {
                    #index_literal => (
                        #type_id,
                        if matches!(access_type, nalfecs::ComponentAccessType::Mutable) {
                            nalfecs::ComponentContainerGuard::mutable(&self.#container_field_ident)
                        } else {
                            nalfecs::ComponentContainerGuard::immutable(&self.#container_field_ident)
                        },
                    ),
                }
            })
            .collect()
    }

    fn component_container_id_checks(
        container_fields: &[ContainerField<'_>],
    ) -> proc_macro2::TokenStream {
        container_fields
            .iter()
            .enumerate()
            .map(|(index, (_container_field_ident, _field_ident, ty))| {
                let index_lit = Self::index_lit(index);
                let type_id = Self::type_id_tokens(ty);

                quote! {
                    if component_type == #type_id {
                        return ::std::option::Option::Some(#index_lit);
                    }
                }
            })
            .collect()
    }

    fn component_container_match_cases(
        container_fields: &[ContainerField<'_>],
    ) -> proc_macro2::TokenStream {
        container_fields
            .iter()
            .enumerate()
            .map(|(index, (container_field_ident, _field_ident, _ty))| {
                let index_lit = Self::index_lit(index);

                quote! {
                    #index_lit => ::std::option::Option::Some(&self.#container_field_ident),
                }
            })
            .collect()
    }

    /// Statements that push each field of `object` onto its component container.
    fn push_components(container_fields: &[ContainerField<'_>]) -> proc_macro2::TokenStream {
        container_fields
            .iter()
            .map(|(container_field_ident, field_ident, _ty)| {
                quote! {
                    self.#container_field_ident.write().__push(object.#field_ident);
                }
            })
            .collect()
    }

    /// A statement that takes the components at `position` out of every component container.
    ///
    /// The components are dropped only after all of them are taken out, so that a `Drop` that
    /// panics leaves the component containers in step with each other.
    fn swap_remove_components(container_fields: &[ContainerField<'_>]) -> proc_macro2::TokenStream {
        if container_fields.is_empty() {
            return proc_macro2::TokenStream::new();
        }

        let removed_components: proc_macro2::TokenStream = container_fields
            .iter()
            .map(|(container_field_ident, _field_ident, _ty)| {
                quote! {
                    self.#container_field_ident.write().__swap_remove(position),
                }
            })
            .collect();

        quote! {
            let _removed_components = (#removed_components);
        }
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

    pub fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream, container_name: &syn::Ident) {
        let item_struct = &self.0;
        let item_name = &item_struct.ident;

        let container_fields = item_struct
            .fields
            .iter()
            .map(|field| {
                let field_ident = field
                    .ident
                    .as_ref()
                    .expect("only structs with named fields are allowed");

                let container_field_ident =
                    syn::Ident::new(&format!("{}_container", field_ident), field_ident.span());

                (container_field_ident, field_ident, &field.ty)
            })
            .collect::<Vec<ContainerField<'_>>>();

        let container_field_definitions = ContainerFieldDefinitions(&container_fields);
        let container_add_calls = ContainerAddCalls(&container_fields);
        let container_remove_calls = Self::container_remove_calls(&container_fields);
        let object_builder_fields = Self::object_builder_fields(&container_fields);

        let container_type_ids = container_fields
            .iter()
            .map(|(_container_field_ident, _field_ident, ty)| Self::type_id_tokens(ty))
            .collect::<syn::punctuated::Punctuated<proc_macro2::TokenStream, syn::Token![,]>>();
        let item_field_count = Self::index_lit(container_fields.len());

        let view_descriptor_component_access_checks =
            Self::view_descriptor_component_access_checks(&container_fields);

        let iter_views_for_match_cases = Self::iter_views_for_match_cases(&container_fields);
        let component_container_id_checks = Self::component_container_id_checks(&container_fields);
        let component_container_match_cases =
            Self::component_container_match_cases(&container_fields);
        let swap_remove_components = Self::swap_remove_components(&container_fields);
        let push_components = Self::push_components(&container_fields);
        let semantic_duplicate_component_type_check =
            Self::semantic_duplicate_component_type_check(&container_fields);

        tokens.extend(quote! {
            #item_struct
            #semantic_duplicate_component_type_check
        });

        tokens.extend(quote! {
            #[derive(Default)]
            pub struct #container_name {
                object_indices: nalfecs::parking_lot::RecursiveRwLock<
                    nalfecs::bytifex_utils::containers::dense_slot_map::DenseSlotMap<
                        (),
                        nalfecs::ObjectIndexInObjectContainer,
                    >,
                >,
                #container_field_definitions
            }

            impl nalfecs::ObjectContainer for #container_name {
                fn view_descriptor(
                    &self,
                    component_accesses: &[nalfecs::ComponentAccess],
                ) -> Option<nalfecs::ComponentViewDescriptorForObjectContainer> {
                    let component_indices = component_accesses
                        .iter()
                        .map(|component_access| {
                            let (type_id, component_access) = match component_access {
                                nalfecs::ComponentAccess::Immutable(type_id) => {
                                    (type_id, nalfecs::ComponentAccessType::Immutable)
                                }
                                nalfecs::ComponentAccess::Mutable(type_id) => {
                                    (type_id, nalfecs::ComponentAccessType::Mutable)
                                }
                            };

                            #view_descriptor_component_access_checks
                            None
                        })
                        .collect::<Option<_>>()?;

                    Some(nalfecs::ComponentViewDescriptorForObjectContainer::new::<Self>(component_indices))
                }

                fn iter_views_for(
                    &self,
                    desc: &nalfecs::ComponentViewDescriptorForObjectContainer,
                ) -> Option<nalfecs::ComponentViewIterator<'_>> {
                    if desc.object_container_type_id() != ::std::any::TypeId::of::<Self>() {
                        return None;
                    }

                    // Lock order: the slot map first, then the component containers in
                    // field order. `add` and `remove` follow the same order, and so does
                    // every view whatever order its descriptor lists the components in.
                    // The slot map is a `RecursiveRwLock`, so a thread that already holds
                    // a view can open another one while `add` or `remove` waits for the
                    // write lock.
                    let object_indices = self.object_indices.read();

                    let accesses = desc.component_container_accesses();
                    let mut lock_order: ::std::vec::Vec<usize> = (0..accesses.len()).collect();
                    lock_order.sort_by_key(|&access_index| accesses[access_index].0);

                    let mut component_containers: ::std::vec::Vec<::std::option::Option<_>> =
                        (0..accesses.len()).map(|_| None).collect();
                    for access_index in lock_order {
                        let (component_container_id, access_type) = &accesses[access_index];
                        component_containers[access_index] = Some(match component_container_id {
                            #iter_views_for_match_cases
                            _ => return None,
                        });
                    }
                    let component_containers = component_containers
                        .into_iter()
                        .collect::<Option<_>>()?;

                    Some(nalfecs::ComponentViewIterator::new(object_indices, component_containers))
                }

                fn object_indices(
                    &self,
                ) -> &::nalfecs::parking_lot::RecursiveRwLock<
                    ::nalfecs::bytifex_utils::containers::dense_slot_map::DenseSlotMap<
                        (),
                        ::nalfecs::ObjectIndexInObjectContainer,
                    >,
                > {
                    &self.object_indices
                }

                fn component_container_id(
                    &self,
                    component_type: ::std::any::TypeId,
                ) -> ::std::option::Option<::nalfecs::ComponentContainerId> {
                    #component_container_id_checks
                    ::std::option::Option::None
                }

                fn component_container(
                    &self,
                    id: ::nalfecs::ComponentContainerId,
                ) -> ::std::option::Option<
                    &::nalfecs::parking_lot::RecursiveRwLock<dyn ::std::any::Any>,
                > {
                    match id {
                        #component_container_match_cases
                        _ => ::std::option::Option::None,
                    }
                }

                fn remove_locked(
                    &self,
                    object_indices: &mut ::nalfecs::bytifex_utils::containers::dense_slot_map::DenseSlotMap<
                        (),
                        ::nalfecs::ObjectIndexInObjectContainer,
                    >,
                    index: ::nalfecs::ObjectIndexInObjectContainer,
                ) {
                    let ::std::option::Option::Some((position, ())) =
                        object_indices.remove_with_position(index)
                    else {
                        return;
                    };

                    #swap_remove_components
                }
            }

            impl #container_name {
                pub const fn component_type_ids() -> &'static [::std::any::TypeId] {
                    static TYPE_IDS: [::std::any::TypeId; #item_field_count] = [
                        #container_type_ids
                    ];

                    &TYPE_IDS
                }

                pub fn new() -> Self {
                    Default::default()
                }

                pub fn add(&self, object: #item_name) -> nalfecs::ObjectIndexInObjectContainer {
                    let mut object_indices = self.object_indices.write();
                    let object_index_in_object_container = object_indices.insert(());

                    #container_add_calls

                    object_index_in_object_container
                }

                pub fn remove(
                    &self,
                    index: nalfecs::ObjectIndexInObjectContainer,
                ) -> Option<#item_name> {
                    let mut object_indices = self.object_indices.write();

                    // Every component container mirrors the slot map's swap-remove.
                    let (position, ()) =
                        object_indices.remove_with_position(index)?;

                    #container_remove_calls

                    Some(#item_name {
                        #object_builder_fields
                    })
                }
            }

            impl nalfecs::ObjectContainerFor<#item_name> for #container_name {
                fn add_object(&self, object: #item_name) -> nalfecs::ObjectIndexInObjectContainer {
                    self.add(object)
                }

                fn remove_object(
                    &self,
                    index: nalfecs::ObjectIndexInObjectContainer,
                ) -> Option<#item_name> {
                    self.remove(index)
                }

                fn add_locked(
                    &self,
                    object_indices: &mut ::nalfecs::bytifex_utils::containers::dense_slot_map::DenseSlotMap<
                        (),
                        ::nalfecs::ObjectIndexInObjectContainer,
                    >,
                    object: #item_name,
                ) -> ::nalfecs::ObjectIndexInObjectContainer {
                    let index = object_indices.insert(());
                    #push_components

                    index
                }
            }

            impl nalfecs::Object for #item_name {
                type Container = #container_name;
            }
        });
    }
}
