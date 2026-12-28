use quote::quote;

/// A struct with named fields, which is what the attribute takes.
pub struct Item {
    attrs: Vec<syn::Attribute>,
    vis: syn::Visibility,
    struct_token: syn::Token![struct],
    ident: syn::Ident,
    /// The fields, without the `#[tracked]` attributes, which only this macro understands.
    fields: syn::FieldsNamed,
    /// The positions of the fields that had a `#[tracked]` attribute, in field order.
    tracked_fields: Vec<usize>,
}

impl syn::parse::Parse for Item {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        const EXPECTED: &str = "expected struct with named fields";

        let syn::DeriveInput {
            attrs,
            vis,
            ident,
            generics,
            data,
        } = input.parse()?;
        let (struct_token, mut fields) = match data {
            syn::Data::Struct(syn::DataStruct {
                struct_token,
                fields: syn::Fields::Named(fields),
                ..
            }) => (struct_token, fields),
            syn::Data::Struct(syn::DataStruct {
                fields: syn::Fields::Unnamed(fields),
                ..
            }) => return Err(syn::Error::new_spanned(fields, EXPECTED)),
            _ => return Err(syn::Error::new_spanned(ident, EXPECTED)),
        };
        // The generated impls are for the struct's name alone, so they fit no generic struct.
        if !generics.params.is_empty() {
            return Err(syn::Error::new_spanned(
                generics,
                "an object type can't have generic parameters",
            ));
        }
        if let Some(where_clause) = generics.where_clause {
            return Err(syn::Error::new_spanned(
                where_clause,
                "an object type can't have a `where` clause",
            ));
        }

        let tracked_fields = fields
            .named
            .iter_mut()
            .enumerate()
            .filter_map(|(position, field)| {
                let attribute_count = field.attrs.len();
                field
                    .attrs
                    .retain(|attribute| !attribute.path().is_ident("tracked"));

                (field.attrs.len() < attribute_count).then_some(position)
            })
            .collect();

        Ok(Self {
            attrs,
            vis,
            struct_token,
            ident,
            fields,
            tracked_fields,
        })
    }
}

impl Item {
    /// Code that doesn't compile if two fields have the same component type.
    fn semantic_duplicate_component_type_check(
        component_types: &[&syn::Type],
    ) -> proc_macro2::TokenStream {
        let uniqueness_impls: proc_macro2::TokenStream = component_types
            .iter()
            .map(|ty| {
                quote! {
                    #[automatically_derived]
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

    pub fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        let Self {
            attrs,
            vis,
            struct_token,
            ident: item_name,
            fields,
            tracked_fields,
        } = self;

        // The id of a field's component container is the position of the field.
        let tracked_component_containers = tracked_fields
            .iter()
            .map(|id| syn::LitInt::new(&id.to_string(), proc_macro2::Span::call_site()))
            .collect::<Vec<_>>();

        let component_types = fields
            .named
            .iter()
            .map(|field| &field.ty)
            .collect::<Vec<_>>();

        // Nested pairs, in field order: `(first, (second, ()))`.
        let component_containers = component_types
            .iter()
            .rev()
            .fold(quote! { () }, |tail, ty| {
                quote! { (::nalfecs::ComponentContainer<#ty>, #tail) }
            });
        let components = fields
            .named
            .iter()
            .rev()
            .fold(quote! { () }, |tail, field| {
                let field_ident = &field.ident;
                quote! { (self.#field_ident, #tail) }
            });

        let semantic_duplicate_component_type_check =
            Self::semantic_duplicate_component_type_check(&component_types);
        let has_component_impls: proc_macro2::TokenStream = component_types
            .iter()
            .map(|ty| {
                quote! {
                    #[automatically_derived]
                    impl ::nalfecs::HasComponent<#ty> for #item_name {}
                }
            })
            .collect();

        tokens.extend(quote! {
            #(#attrs)*
            #vis #struct_token #item_name #fields
            #semantic_duplicate_component_type_check

            #[automatically_derived]
            impl ::nalfecs::Object for #item_name {
                type ComponentContainers = #component_containers;

                const TRACKED_COMPONENT_CONTAINERS: &'static [::nalfecs::ComponentContainerId] =
                    &[#(#tracked_component_containers),*];

                fn into_components(
                    self,
                ) -> <Self::ComponentContainers as ::nalfecs::ComponentContainers>::Components {
                    #components
                }
            }

            #has_component_impls
        });
    }
}
