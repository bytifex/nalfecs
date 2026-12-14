mod container_iter;
mod crate_path;
mod object;

use proc_macro::TokenStream;

#[proc_macro_attribute]
pub fn object(arg: TokenStream, input: TokenStream) -> TokenStream {
    object::object(arg, input)
}

#[proc_macro]
pub fn type_descriptors(input: TokenStream) -> TokenStream {
    container_iter::type_descriptors(input)
}

#[proc_macro]
pub fn component_list(input: TokenStream) -> TokenStream {
    container_iter::component_list(input)
}

#[proc_macro]
pub fn container_iter(input: TokenStream) -> TokenStream {
    container_iter::container_iter(input)
}

#[proc_macro]
pub fn container_iter_debug(input: TokenStream) -> TokenStream {
    let tokens = container_iter::container_iter(input);
    eprintln!("{}", tokens);
    tokens
}

#[proc_macro]
pub fn container_get(input: TokenStream) -> TokenStream {
    container_iter::container_get(input)
}

#[proc_macro]
pub fn removed_iter(input: TokenStream) -> TokenStream {
    container_iter::removed_iter(input)
}

#[proc_macro]
pub fn object_container_iter(input: TokenStream) -> TokenStream {
    container_iter::object_container_iter(input)
}

#[proc_macro]
pub fn container_get_debug(input: TokenStream) -> TokenStream {
    let tokens = container_iter::container_get(input);
    eprintln!("{}", tokens);
    tokens
}
