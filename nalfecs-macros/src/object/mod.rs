mod arg;
mod args;
mod item;

use proc_macro::TokenStream;

use crate::object::{args::Args, item::Item};

pub fn object(arg: TokenStream, input: TokenStream) -> TokenStream {
    let args: Args = syn::parse_macro_input!(arg);
    let item: Item = syn::parse_macro_input!(input);

    // `Ball` is stored in `BallContainer` unless named otherwise.
    let container_name = args
        .container_name()
        .cloned()
        .unwrap_or_else(|| item.default_container_name());
    let tokens = item.to_tokens(&crate::crate_path::nalfecs(), &container_name);
    if args.debug() {
        eprintln!("{tokens}");
    }
    tokens.into()
}
