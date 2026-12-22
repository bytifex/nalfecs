use crate::object::arg::{Arg, ArgKind};

pub struct Args {
    container_name: syn::Ident,
    debug: bool,
}

impl Args {
    pub fn container_name(&self) -> &syn::Ident {
        &self.container_name
    }

    pub fn debug(&self) -> bool {
        self.debug
    }
}

impl syn::parse::Parse for Args {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let span = input.span();
        let args = syn::punctuated::Punctuated::<Arg, syn::Token![,]>::parse_terminated(input)?;

        let mut debug = false;
        let mut container_name = None;
        for arg in args {
            let is_given_twice = match arg.kind {
                ArgKind::Debug => std::mem::replace(&mut debug, true),
                ArgKind::ContainerName(name) => container_name.replace(name).is_some(),
            };
            if is_given_twice {
                return Err(syn::Error::new(arg.span, "argument is given twice"));
            }
        }

        Ok(Self {
            debug,
            container_name: container_name
                .ok_or_else(|| syn::Error::new(span, "missing argument = `container_name`"))?,
        })
    }
}
