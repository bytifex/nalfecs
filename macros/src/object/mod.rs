mod arg;
mod args;
mod item;

use proc_macro2::TokenStream;

use crate::object::{args::Args, item::Item};

/// The code that the `object` attribute with the arguments `args` makes of `input`.
pub fn expand(args: TokenStream, input: TokenStream) -> syn::Result<TokenStream> {
    let args: Args = syn::parse2(args)?;
    let item: Item = syn::parse2(input)?;

    let mut tokens = TokenStream::new();
    item.to_tokens(&mut tokens);

    if args.debug() {
        eprintln!("{tokens}");
    }

    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use proc_macro2::{Delimiter, TokenStream, TokenTree};
    use quote::quote;

    use super::expand;

    /// The tokens of `stream` as text, one entry per token. Two streams with the same entries
    /// are the same code: how the tokens were spaced is left out.
    fn tokens(stream: TokenStream) -> Vec<String> {
        stream
            .into_iter()
            .flat_map(|token| match token {
                TokenTree::Group(group) => {
                    let (open, close) = match group.delimiter() {
                        Delimiter::Parenthesis => ("(", ")"),
                        Delimiter::Brace => ("{", "}"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::None => ("", ""),
                    };
                    let mut all = vec![open.to_owned()];
                    all.extend(tokens(group.stream()));
                    all.push(close.to_owned());

                    all
                }
                token => vec![token.to_string()],
            })
            .collect()
    }

    /// The message of the error that the attribute gives for `input`.
    fn error(args: TokenStream, input: TokenStream) -> String {
        match expand(args, input) {
            Ok(expanded) => panic!("the attribute accepted the input: {expanded}"),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn a_struct_becomes_an_object_type() {
        let expanded = expand(
            quote! {},
            quote! {
                /// A monster.
                #[derive(Debug)]
                pub struct Monster {
                    pub position: Position,
                    #[tracked]
                    #[allow(dead_code)]
                    health: Option<Health>,
                }
            },
        )
        .expect("the attribute accepts a struct with named fields");

        let expected = quote! {
            /// A monster.
            #[derive(Debug)]
            pub struct Monster {
                pub position: Position,
                #[allow(dead_code)]
                health: Option<Health>,
            }

            const _: () = {
                trait __NalfecsUniqueComponentType<T> {}
                struct __NalfecsUniqueComponentTypeChecker;

                #[automatically_derived]
                impl __NalfecsUniqueComponentType<Position>
                    for __NalfecsUniqueComponentTypeChecker {}
                #[automatically_derived]
                impl __NalfecsUniqueComponentType<Option<Health>>
                    for __NalfecsUniqueComponentTypeChecker {}
            };

            #[automatically_derived]
            impl ::nalfecs::Object for Monster {
                type ComponentContainers = (
                    ::nalfecs::ComponentContainer<Position>,
                    (::nalfecs::ComponentContainer<Option<Health>>, ())
                );

                const TRACKED_COMPONENT_CONTAINERS: &'static [::nalfecs::ComponentContainerId] =
                    &[1];

                fn into_components(
                    self,
                ) -> <Self::ComponentContainers as ::nalfecs::ComponentContainers>::Components {
                    (self.position, (self.health, ()))
                }
            }

            #[automatically_derived]
            impl ::nalfecs::HasComponent<Position> for Monster {}
            #[automatically_derived]
            impl ::nalfecs::HasComponent<Option<Health>> for Monster {}
        };
        assert_eq!(tokens(expanded), tokens(expected));
    }

    #[test]
    fn a_struct_without_a_tracked_field_tracks_no_component_container() {
        let expanded = expand(quote! {}, quote! { struct Rock { position: Position } })
            .expect("the attribute accepts a struct with named fields");
        let expanded = tokens(expanded);
        let empty_list = tokens(quote! { = &[]; });

        assert!(
            expanded
                .windows(empty_list.len())
                .any(|window| window == empty_list),
            "{expanded:?}"
        );
    }

    #[test]
    fn an_unknown_argument_is_refused() {
        assert_eq!(
            error(
                quote! { container_name = "RockContainer" },
                quote! { struct Rock { position: Position } },
            ),
            "unknown argument: container_name"
        );
    }

    #[test]
    fn an_argument_that_is_given_twice_is_refused() {
        assert_eq!(
            error(
                quote! { debug, debug },
                quote! { struct Rock { position: Position } },
            ),
            "argument is given twice"
        );
    }

    #[test]
    fn what_is_not_a_struct_with_named_fields_is_refused() {
        for input in [
            quote! { struct Rock(Position); },
            quote! { struct Rock; },
            quote! { enum Rock { Small, Large } },
            quote! { union Rock { position: u32 } },
        ] {
            assert_eq!(error(quote! {}, input), "expected struct with named fields");
        }
    }

    #[test]
    fn a_generic_struct_is_refused() {
        for input in [
            quote! { struct Crate<T> { content: T } },
            quote! { struct Crate<'a> { content: &'a str } },
            quote! { struct Crate<const N: usize> { content: [u8; N] } },
        ] {
            assert_eq!(
                error(quote! {}, input),
                "an object type can't have generic parameters"
            );
        }
    }

    #[test]
    fn a_struct_with_a_where_clause_is_refused() {
        assert_eq!(
            error(
                quote! {},
                quote! { struct Crate where u8: Copy { content: u8 } },
            ),
            "an object type can't have a `where` clause"
        );
    }
}
