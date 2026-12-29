use crate::object::arg::{Arg, ArgKind};

pub struct Args {
    debug: bool,
    name: Option<syn::LitStr>,
}

impl Args {
    pub fn debug(&self) -> bool {
        self.debug
    }

    /// The name that was given for the object type, if one was.
    pub fn name(&self) -> Option<&syn::LitStr> {
        self.name.as_ref()
    }
}

impl syn::parse::Parse for Args {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let args = syn::punctuated::Punctuated::<Arg, syn::Token![,]>::parse_terminated(input)?;

        let mut debug = false;
        let mut name = None;
        for arg in args {
            let is_given_twice = match arg.kind {
                ArgKind::Debug => std::mem::replace(&mut debug, true),
                ArgKind::Name(given) => name.replace(given).is_some(),
            };
            if is_given_twice {
                return Err(syn::Error::new(arg.span, "argument is given twice"));
            }
        }

        Ok(Self { debug, name })
    }
}
