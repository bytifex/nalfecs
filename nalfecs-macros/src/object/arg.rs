use proc_macro2::Span;

pub struct Arg {
    pub span: Span,
    pub kind: ArgKind,
}

pub enum ArgKind {
    Debug,
    /// `name = "..."`, with a name that is not empty.
    Name(syn::LitStr),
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
            } else if ident == "name" {
                input.parse::<syn::Token![=]>()?;
                let name: syn::LitStr = input.parse()?;
                if name.value().is_empty() {
                    return Err(syn::Error::new_spanned(name, "the name can't be empty"));
                }

                Ok(Arg {
                    span,
                    kind: ArgKind::Name(name),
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
