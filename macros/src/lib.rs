mod object;

use proc_macro::TokenStream;

#[proc_macro_attribute]
pub fn object(arg: TokenStream, input: TokenStream) -> TokenStream {
    object::object(arg, input)
}
