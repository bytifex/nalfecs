use proc_macro2::Span;

pub struct Arg {
    pub span: Span,
    pub kind: ArgKind,
}

pub enum ArgKind {
    Debug,
    ContainerName(syn::Ident),
}

impl syn::parse::Parse for Arg {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let span = input.span();
        let ident: Option<syn::Ident> = input.parse()?;

        if let Some(ident) = ident {
            if ident == "container_name" {
                input.parse::<syn::Token![=]>()?;
                Ok(Arg {
                    span,
                    kind: ArgKind::ContainerName(parse_container_name(input)?),
                })
            } else if ident == "debug" {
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

impl ArgKind {
    pub fn is_mutually_exclusive_with(&self, other: &ArgKind) -> bool {
        match (self, other) {
            (ArgKind::ContainerName(_), ArgKind::ContainerName(_)) => true,
            (ArgKind::Debug, ArgKind::Debug) => true,

            (ArgKind::Debug, ArgKind::ContainerName(_)) => false,
            (ArgKind::ContainerName(_), ArgKind::Debug) => false,
        }
    }
}

/// `container_name = "BoxContainer"` or `container_name = BoxContainer`.
fn parse_container_name(input: syn::parse::ParseStream) -> syn::Result<syn::Ident> {
    if input.peek(syn::LitStr) {
        let name = input.parse::<syn::LitStr>()?;
        name.parse::<syn::Ident>().map_err(|_| {
            syn::Error::new(
                name.span(),
                format!(
                    "`container_name` must be a valid type name, found {:?}",
                    name.value()
                ),
            )
        })
    } else {
        input.parse::<syn::Ident>().map_err(|error| {
            syn::Error::new(
                error.span(),
                "expected the container's type name, like `container_name = BoxContainer`",
            )
        })
    }
}
