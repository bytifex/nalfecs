use quote::quote;

pub struct ContainerAddCalls<'a>(pub &'a [(syn::Ident, &'a syn::Ident, &'a syn::Type)]);

impl quote::ToTokens for ContainerAddCalls<'_> {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        for (container_field_ident, field_ident, _field_type) in self.0.iter() {
            tokens.extend(quote! {
                {
                    let mut component_container = self.#container_field_ident.write();
                    component_container.__push(object.#field_ident);

                    debug_assert_eq!(
                        component_container.len(),
                        object_indices.len(),
                        "component containers diverged while adding object"
                    );
                }
            });
        }
    }
}
