mod arg;
mod args;
mod item;

use proc_macro::TokenStream;

use crate::object::{args::Args, item::Item};

pub fn object(arg: TokenStream, input: TokenStream) -> TokenStream {
    let args: Args = syn::parse_macro_input!(arg);
    let item: Item = syn::parse_macro_input!(input);

    let tokens = item.to_tokens(&crate::crate_path::nalfecs(), args.container_name());
    if args.debug() {
        eprintln!("{tokens}");
    }
    tokens.into()
}
