use quote::{ToTokens, quote, quote_spanned};
use syn::{ext::IdentExt, spanned::Spanned};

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

        // Everything that is wrong with the struct is reported at once.
        let mut errors = None;
        // The generated impls are for the struct's name alone, so they fit no generic struct.
        if !generics.params.is_empty() {
            let error =
                syn::Error::new_spanned(&generics, "an object type can't have generic parameters");
            errors = Some(joined(errors, error));
        }
        if let Some(where_clause) = &generics.where_clause {
            let error =
                syn::Error::new_spanned(where_clause, "an object type can't have a `where` clause");
            errors = Some(joined(errors, error));
        }

        let (struct_token, mut fields) = match data {
            syn::Data::Struct(syn::DataStruct {
                struct_token,
                fields: syn::Fields::Named(fields),
                ..
            }) => (struct_token, fields),
            syn::Data::Struct(syn::DataStruct {
                fields: syn::Fields::Unnamed(fields),
                ..
            }) => {
                let error = syn::Error::new_spanned(fields, EXPECTED);
                return Err(joined(errors, error));
            }
            _ => {
                let error = syn::Error::new_spanned(ident, EXPECTED);
                return Err(joined(errors, error));
            }
        };

        let mut tracked_fields = Vec::new();
        for (position, field) in fields.named.iter_mut().enumerate() {
            let mut is_tracked = false;
            field.attrs.retain(|attribute| {
                if !attribute.path().is_ident("tracked") {
                    return true;
                }

                if !matches!(attribute.meta, syn::Meta::Path(_)) {
                    let error =
                        syn::Error::new_spanned(attribute, "`#[tracked]` takes no arguments");
                    errors = Some(joined(errors.take(), error));
                }
                if std::mem::replace(&mut is_tracked, true) {
                    let error = syn::Error::new_spanned(attribute, "`#[tracked]` is given twice");
                    errors = Some(joined(errors.take(), error));
                }

                false
            });

            if is_tracked {
                tracked_fields.push(position);
            }
        }

        // Two fields whose types are written the same way. Two names for one type are left to
        // the compiler: the generated `HasComponent` impls of the two fields conflict then.
        let written = |field: &syn::Field| field.ty.to_token_stream().to_string();
        for (position, field) in fields.named.iter().enumerate() {
            let first = fields
                .named
                .iter()
                .take(position)
                .find(|earlier| written(earlier) == written(field));
            if let Some(first) = first {
                let error = syn::Error::new_spanned(
                    &field.ty,
                    format!(
                        "`{}` has the same component type as `{}`: an object type has one \
                         component of each type",
                        field.ident.to_token_stream(),
                        first.ident.to_token_stream(),
                    ),
                );
                errors = Some(joined(errors, error));
            }
        }

        if let Some(errors) = errors {
            return Err(errors);
        }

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

/// `error` behind the errors collected in `errors`, as one error that reports them all.
fn joined(errors: Option<syn::Error>, error: syn::Error) -> syn::Error {
    match errors {
        Some(mut errors) => {
            errors.combine(error);

            errors
        }
        None => error,
    }
}

impl Item {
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
        // The same nesting as a pattern, which binds each component to the name of its field.
        let components_pattern = fields
            .named
            .iter()
            .rev()
            .fold(quote! { () }, |tail, field| {
                let field_ident = &field.ident;
                quote! { (#field_ident, #tail) }
            });
        let field_idents = fields.named.iter().map(|field| &field.ident);
        // The names as they are meant, without the `r#` of a raw identifier.
        let name = item_name.unraw().to_string();
        let component_names = fields
            .named
            .iter()
            .filter_map(|field| field.ident.as_ref())
            .map(|field_ident| field_ident.unraw().to_string());
        let component_by_type: proc_macro2::TokenStream = fields
            .named
            .iter()
            .map(|field| {
                let (field_ident, ty) = (&field.ident, &field.ty);
                quote! {
                    if component_type == ::core::any::TypeId::of::<#ty>() {
                        return ::core::option::Option::Some(&self.#field_ident);
                    }
                }
            })
            .collect();

        let has_component_impls: proc_macro2::TokenStream = component_types
            .iter()
            .map(|ty| {
                // Located at the field's type: two fields of one type under two names make
                // two of these impls conflict, and the compiler then points at the fields.
                let at_type = proc_macro2::Span::call_site().located_at(ty.span());
                quote_spanned! { at_type =>
                    #[automatically_derived]
                    impl ::nalfecs::HasComponent<#ty> for #item_name {}
                }
            })
            .collect();

        tokens.extend(quote! {
            #(#attrs)*
            #vis #struct_token #item_name #fields

            #[automatically_derived]
            impl ::nalfecs::Object for #item_name {
                type ComponentContainers = #component_containers;

                const TRACKED_COMPONENT_CONTAINERS: &'static [::nalfecs::ComponentContainerId] =
                    &[#(#tracked_component_containers),*];

                const NAME: &'static str = #name;

                const COMPONENT_NAMES: &'static [&'static str] = &[#(#component_names),*];

                fn into_components(
                    self,
                ) -> <Self::ComponentContainers as ::nalfecs::ComponentContainers>::Components {
                    #components
                }

                fn from_components(
                    #components_pattern: <Self::ComponentContainers as ::nalfecs::ComponentContainers>::Components,
                ) -> Self {
                    Self { #(#field_idents),* }
                }

                fn component(
                    &self,
                    component_type: ::core::any::TypeId,
                ) -> ::core::option::Option<&dyn ::core::any::Any> {
                    #component_by_type

                    ::core::option::Option::None
                }
            }

            #has_component_impls
        });
    }
}
