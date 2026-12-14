//! The procedural macros of [nalfecs](https://docs.rs/nalfecs). Use them
//! through nalfecs, which re-exports them and documents them with examples:
//! the code they generate refers to nalfecs's items.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod container_iter;
mod crate_path;
mod object;

use proc_macro::TokenStream;

/// `#[nalfecs::object]`: makes a struct an object; see `nalfecs::object`.
#[proc_macro_attribute]
pub fn object(arg: TokenStream, input: TokenStream) -> TokenStream {
    object::object(arg, input)
}

/// `nalfecs::type_descriptors!`: a view's component list, as a value.
#[proc_macro]
pub fn type_descriptors(input: TokenStream) -> TokenStream {
    container_iter::type_descriptors(input)
}

/// `nalfecs::component_list!`: the type of a view's component list.
#[proc_macro]
pub fn component_list(input: TokenStream) -> TokenStream {
    container_iter::component_list(input)
}

/// `nalfecs::container_iter!`: iterates every object of a view.
#[proc_macro]
pub fn container_iter(input: TokenStream) -> TokenStream {
    container_iter::container_iter(input)
}

/// Like `container_iter!`, and prints the generated code.
#[proc_macro]
pub fn container_iter_debug(input: TokenStream) -> TokenStream {
    let tokens = container_iter::container_iter(input);
    eprintln!("{}", tokens);
    tokens
}

/// `nalfecs::container_get!`: the components of one object of a view.
#[proc_macro]
pub fn container_get(input: TokenStream) -> TokenStream {
    container_iter::container_get(input)
}

/// `nalfecs::removed_iter!`: iterates removed objects like a view.
#[proc_macro]
pub fn removed_iter(input: TokenStream) -> TokenStream {
    container_iter::removed_iter(input)
}

/// `nalfecs::object_container_iter!`: iterates one object type's part of a view.
#[proc_macro]
pub fn object_container_iter(input: TokenStream) -> TokenStream {
    container_iter::object_container_iter(input)
}

/// Like `container_get!`, and prints the generated code.
#[proc_macro]
pub fn container_get_debug(input: TokenStream) -> TokenStream {
    let tokens = container_iter::container_get(input);
    eprintln!("{}", tokens);
    tokens
}
