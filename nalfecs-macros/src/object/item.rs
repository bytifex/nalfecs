use quote::{ToTokens, quote, quote_spanned};
use syn::{ext::IdentExt, spanned::Spanned};

/// A struct with named fields, which is what the attribute takes.
pub struct Item {
    attrs: Vec<syn::Attribute>,
    vis: syn::Visibility,
    struct_token: syn::Token![struct],
    ident: syn::Ident,
    /// The fields, without the `#[tracked]` and `#[name]` attributes, which only this macro
    /// understands.
    fields: syn::FieldsNamed,
    /// The positions of the fields that had a `#[tracked]` attribute, in field order.
    tracked_fields: Vec<usize>,
    /// The name of each field, in field order: the one its `#[name]` attribute gave, or else
    /// its identifier without the `r#` of a raw one.
    component_names: Vec<syn::LitStr>,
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
        let mut component_names = Vec::new();
        for (position, field) in fields.named.iter_mut().enumerate() {
            let mut is_tracked = false;
            let mut given_name = None;
            let mut has_name_attribute = false;
            field.attrs.retain(|attribute| {
                if attribute.path().is_ident("name") {
                    match name_of(attribute) {
                        Ok(name) => given_name = Some(name),
                        Err(error) => errors = Some(joined(errors.take(), error)),
                    }
                    if std::mem::replace(&mut has_name_attribute, true) {
                        let error = syn::Error::new_spanned(attribute, "`#[name]` is given twice");
                        errors = Some(joined(errors.take(), error));
                    }

                    return false;
                }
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

            // Without a given name, it is the identifier without the `r#` of a raw one.
            let own_name = field
                .ident
                .as_ref()
                .map(|ident| syn::LitStr::new(&ident.unraw().to_string(), ident.span()));
            component_names.extend(given_name.or(own_name));
        }

        let field_idents: Vec<_> = fields.named.iter().map(|field| &field.ident).collect();
        for (position, name) in component_names.iter().enumerate() {
            let first = component_names[..position]
                .iter()
                .position(|earlier| earlier.value() == name.value());
            if let Some(first) = first {
                let error = syn::Error::new_spanned(
                    name,
                    format!(
                        "`{}` has the same name as `{}`: an object type has one field of each \
                         name",
                        field_idents[position].to_token_stream(),
                        field_idents[first].to_token_stream(),
                    ),
                );
                errors = Some(joined(errors, error));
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
            component_names,
        })
    }
}

/// The name that the attribute `#[name = "..."]` of a field gives.
fn name_of(attribute: &syn::Attribute) -> syn::Result<syn::LitStr> {
    let syn::Meta::NameValue(syn::MetaNameValue {
        value:
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(name),
                ..
            }),
        ..
    }) = &attribute.meta
    else {
        return Err(syn::Error::new_spanned(
            attribute,
            "`#[name]` takes a string: `#[name = \"...\"]`",
        ));
    };
    if name.value().is_empty() {
        return Err(syn::Error::new_spanned(name, "the name can't be empty"));
    }

    Ok(syn::LitStr::new(&name.value(), name.span()))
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
    /// Adds the struct and what makes it an object type to `tokens`. `name` is the name that
    /// was given for the object type; without one it is the name of the struct.
    pub fn to_tokens(&self, name: Option<&syn::LitStr>, tokens: &mut proc_macro2::TokenStream) {
        let Self {
            attrs,
            vis,
            struct_token,
            ident: item_name,
            fields,
            tracked_fields,
            component_names,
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
        // Without the `r#` of a raw identifier, which is not part of the name.
        let name = name.map_or_else(|| item_name.unraw().to_string(), syn::LitStr::value);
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
