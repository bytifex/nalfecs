use crate::object::arg::{Arg, ArgKind};

pub struct Args {
    debug: bool,
}

impl Args {
    pub fn debug(&self) -> bool {
        self.debug
    }
}

impl syn::parse::Parse for Args {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let args = syn::punctuated::Punctuated::<Arg, syn::Token![,]>::parse_terminated(input)?;

        let mut debug = false;
        for arg in args {
            let is_given_twice = match arg.kind {
                ArgKind::Debug => std::mem::replace(&mut debug, true),
            };
            if is_given_twice {
                return Err(syn::Error::new(arg.span, "argument is given twice"));
            }
        }

        Ok(Self { debug })
    }
}
