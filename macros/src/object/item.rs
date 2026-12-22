use quote::quote;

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
    /// `C`, if `ty` is written as `Option<C>`.
    fn option_argument(ty: &syn::Type) -> Option<&syn::Type> {
        let syn::Type::Path(type_path) = ty else {
            return None;
        };
        let segment = type_path.path.segments.last()?;
        if segment.ident != "Option" {
            return None;
        }
        let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
            return None;
        };

        match arguments.args.first() {
            Some(syn::GenericArgument::Type(argument)) if arguments.args.len() == 1 => {
                Some(argument)
            }
            _ => None,
        }
    }

    /// Code that doesn't compile if two fields have the same component type, or if one field
    /// is the `Option` of another field's type. A list entry `Option<C>` could mean either
    /// field then.
    fn semantic_duplicate_component_type_check(
        component_types: &[&syn::Type],
    ) -> proc_macro2::TokenStream {
        let uniqueness_impls: proc_macro2::TokenStream = component_types
            .iter()
            .map(|ty| {
                let ty = Self::option_argument(ty).unwrap_or(ty);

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
        // The struct without the `#[tracked]` attributes, which only this macro understands.
        let mut item_struct = self.0.clone();
        let tracked_component_containers = item_struct
            .fields
            .iter_mut()
            .enumerate()
            .filter_map(|(id, field)| {
                let attribute_count = field.attrs.len();
                field
                    .attrs
                    .retain(|attribute| !attribute.path().is_ident("tracked"));

                (field.attrs.len() < attribute_count)
                    .then(|| syn::LitInt::new(&id.to_string(), proc_macro2::Span::call_site()))
            })
            .collect::<Vec<_>>();

        let item_struct = &item_struct;
        let item_name = &item_struct.ident;
        let visibility = &item_struct.vis;

        let fields = item_struct
            .fields
            .iter()
            .map(|field| {
                let field_ident = field
                    .ident
                    .as_ref()
                    .expect("only structs with named fields are allowed");

                (field_ident, &field.ty)
            })
            .collect::<Vec<_>>();
        let component_types = fields
            .iter()
            .map(|(_field_ident, ty)| *ty)
            .collect::<Vec<_>>();

        // Nested pairs, in field order: `(first, (second, ()))`.
        let component_containers = component_types
            .iter()
            .rev()
            .fold(quote! { () }, |tail, ty| {
                quote! { (::nalfecs::ComponentContainer<#ty>, #tail) }
            });
        let components = fields
            .iter()
            .rev()
            .fold(quote! { () }, |tail, (field_ident, _ty)| {
                quote! { (self.#field_ident, #tail) }
            });

        let semantic_duplicate_component_type_check =
            Self::semantic_duplicate_component_type_check(&component_types);
        let has_component_impls: proc_macro2::TokenStream = component_types
            .iter()
            .map(|ty| {
                quote! {
                    impl ::nalfecs::HasComponent<#ty> for #item_name {}
                }
            })
            .collect();

        tokens.extend(quote! {
            #item_struct
            #semantic_duplicate_component_type_check

            #[allow(dead_code)]
            #visibility type #container_name = ::nalfecs::ObjectContainerOf<#item_name>;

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
