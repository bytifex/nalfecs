use proc_macro2::TokenStream;
use quote::quote;

pub struct ContainerFieldDefinitions<'a>(
    pub &'a TokenStream,
    pub &'a [(syn::Ident, &'a syn::Ident, &'a syn::Type)],
);

impl quote::ToTokens for ContainerFieldDefinitions<'_> {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        let krate = self.0;
        for (container_field_ident, _field_ident, field_type) in self.1.iter() {
            tokens.extend(quote! {
                #container_field_ident: #krate::__private::Sealed<
                    #krate::__private::parking_lot::RwLock<#krate::ComponentContainer<#field_type>>
                >,
            });
        }
    }
}
