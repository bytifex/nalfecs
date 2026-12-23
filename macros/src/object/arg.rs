use proc_macro2::Span;

pub struct Arg {
    pub span: Span,
    pub kind: ArgKind,
}

pub enum ArgKind {
    Debug,
}

impl syn::parse::Parse for Arg {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let span = input.span();
        let ident: Option<syn::Ident> = input.parse()?;

        if let Some(ident) = ident {
            if ident == "debug" {
                Ok(Arg {
                    span,
                    kind: ArgKind::Debug,
                })
            } else {
                Err(syn::Error::new(
                    ident.span(),
                    format!("unknown argument: {}", ident),
                ))
            }
        } else {
            Err(syn::Error::new(span, "expected ident"))
        }
    }
}
