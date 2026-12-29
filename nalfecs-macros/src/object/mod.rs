mod arg;
mod args;
mod item;

use proc_macro2::TokenStream;

use crate::object::{args::Args, item::Item};

/// The code that the `object` attribute with the arguments `args` makes of `input`.
pub fn expand(args: TokenStream, input: TokenStream) -> syn::Result<TokenStream> {
    // An error in the arguments doesn't hide one in the struct.
    let (args, item) = match (syn::parse2::<Args>(args), syn::parse2::<Item>(input)) {
        (Ok(args), Ok(item)) => (args, item),
        (Err(mut error), Err(item_error)) => {
            error.combine(item_error);

            return Err(error);
        }
        (Err(error), Ok(_)) | (Ok(_), Err(error)) => return Err(error),
    };

    let mut tokens = TokenStream::new();
    item.to_tokens(args.name(), &mut tokens);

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

    /// The messages of the errors that the attribute gives for `input`.
    fn errors(args: TokenStream, input: TokenStream) -> Vec<String> {
        match expand(args, input) {
            Ok(expanded) => panic!("the attribute accepted the input: {expanded}"),
            Err(error) => error.into_iter().map(|error| error.to_string()).collect(),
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

            #[automatically_derived]
            impl ::nalfecs::Object for Monster {
                type ComponentContainers = (
                    ::nalfecs::ComponentContainer<Position>,
                    (::nalfecs::ComponentContainer<Option<Health>>, ())
                );

                const TRACKED_COMPONENT_CONTAINERS: &'static [::nalfecs::ComponentContainerId] =
                    &[1];

                const NAME: &'static str = "Monster";

                const COMPONENT_NAMES: &'static [&'static str] = &["position", "health"];

                fn into_components(
                    self,
                ) -> <Self::ComponentContainers as ::nalfecs::ComponentContainers>::Components {
                    (self.position, (self.health, ()))
                }

                fn from_components(
                    (position, (health, ())):
                        <Self::ComponentContainers as ::nalfecs::ComponentContainers>::Components,
                ) -> Self {
                    Self { position, health }
                }

                fn component(
                    &self,
                    component_type: ::core::any::TypeId,
                ) -> ::core::option::Option<&dyn ::core::any::Any> {
                    if component_type == ::core::any::TypeId::of::<Position>() {
                        return ::core::option::Option::Some(&self.position);
                    }
                    if component_type == ::core::any::TypeId::of::<Option<Health>>() {
                        return ::core::option::Option::Some(&self.health);
                    }

                    ::core::option::Option::None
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
    fn the_names_of_raw_identifiers_are_given_without_their_prefix() {
        let expanded = expand(
            quote! {},
            quote! { struct r#Box { r#type: Kind, position: Position } },
        )
        .expect("the attribute accepts a struct with named fields");
        let expanded = tokens(expanded);
        let names = tokens(quote! {
            const NAME: &'static str = "Box";

            const COMPONENT_NAMES: &'static [&'static str] = &["type", "position"];
        });

        assert!(
            expanded.windows(names.len()).any(|window| window == names),
            "{expanded:?}"
        );
    }

    #[test]
    fn given_names_replace_those_of_the_struct_and_its_fields() {
        let expanded = expand(
            quote! { name = "Enemy" },
            quote! {
                struct Monster {
                    position: Position,
                    #[name = "armour"]
                    #[tracked]
                    plating: Armour,
                }
            },
        )
        .expect("the attribute accepts a struct with named fields");
        let expanded = tokens(expanded);
        let has = |part: TokenStream| {
            let part = tokens(part);

            expanded.windows(part.len()).any(|window| window == part)
        };

        assert!(
            has(quote! {
                const NAME: &'static str = "Enemy";

                const COMPONENT_NAMES: &'static [&'static str] = &["position", "armour"];
            }),
            "{expanded:?}"
        );
        // The struct is kept without the attribute.
        assert!(
            has(quote! { struct Monster { position: Position, plating: Armour, } }),
            "{expanded:?}"
        );
    }

    #[test]
    fn a_name_argument_that_gives_no_name_is_refused() {
        let rock = || quote! { struct Rock { position: Position } };

        assert_eq!(errors(quote! { name }, rock()), ["expected `=`"]);
        assert_eq!(
            errors(quote! { name = 3 }, rock()),
            ["expected string literal"]
        );
        assert_eq!(
            errors(quote! { name = "" }, rock()),
            ["the name can't be empty"]
        );
        assert_eq!(
            errors(quote! { name = "Stone", name = "Boulder" }, rock()),
            ["argument is given twice"]
        );
    }

    #[test]
    fn a_name_attribute_that_gives_no_name_is_refused() {
        for input in [
            quote! { struct Rock { #[name] position: Position } },
            quote! { struct Rock { #[name("place")] position: Position } },
            quote! { struct Rock { #[name = 3] position: Position } },
        ] {
            assert_eq!(
                errors(quote! {}, input),
                ["`#[name]` takes a string: `#[name = \"...\"]`"]
            );
        }
        assert_eq!(
            errors(
                quote! {},
                quote! { struct Rock { #[name = ""] position: Position } },
            ),
            ["the name can't be empty"]
        );
    }

    #[test]
    fn a_name_attribute_that_is_given_twice_is_refused() {
        assert_eq!(
            errors(
                quote! {},
                quote! { struct Rock { #[name = "place"] #[name = "spot"] position: Position } },
            ),
            ["`#[name]` is given twice"]
        );
    }

    #[test]
    fn two_fields_of_one_name_are_refused() {
        assert_eq!(
            errors(
                quote! {},
                quote! {
                    struct Rock {
                        #[name = "size"]
                        extent: Extent,
                        position: Position,
                        size: Size,
                        #[name = "position"]
                        place: Place,
                    }
                },
            ),
            [
                "`size` has the same name as `extent`: an object type has one field of each name",
                "`place` has the same name as `position`: an object type has one field of each \
                 name",
            ]
        );
    }

    #[test]
    fn an_unknown_argument_is_refused() {
        assert_eq!(
            errors(
                quote! { container_name = "RockContainer" },
                quote! { struct Rock { position: Position } },
            ),
            ["unknown argument: container_name"]
        );
    }

    #[test]
    fn an_argument_that_is_given_twice_is_refused() {
        assert_eq!(
            errors(
                quote! { debug, debug },
                quote! { struct Rock { position: Position } },
            ),
            ["argument is given twice"]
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
            assert_eq!(
                errors(quote! {}, input),
                ["expected struct with named fields"]
            );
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
                errors(quote! {}, input),
                ["an object type can't have generic parameters"]
            );
        }
    }

    #[test]
    fn a_struct_with_a_where_clause_is_refused() {
        assert_eq!(
            errors(
                quote! {},
                quote! { struct Crate where u8: Copy { content: u8 } },
            ),
            ["an object type can't have a `where` clause"]
        );
    }

    #[test]
    fn a_tracked_attribute_with_arguments_is_refused() {
        for input in [
            quote! { struct Rock { #[tracked(always)] position: Position } },
            quote! { struct Rock { #[tracked = "always"] position: Position } },
        ] {
            assert_eq!(
                errors(quote! {}, input),
                ["`#[tracked]` takes no arguments"]
            );
        }
    }

    #[test]
    fn a_tracked_attribute_that_is_given_twice_is_refused() {
        assert_eq!(
            errors(
                quote! {},
                quote! { struct Rock { #[tracked] #[tracked] position: Position } },
            ),
            ["`#[tracked]` is given twice"]
        );
    }

    #[test]
    fn two_fields_of_one_component_type_are_refused() {
        assert_eq!(
            errors(
                quote! {},
                quote! {
                    struct Rock {
                        position: Option<Position>,
                        size: Size,
                        origin: Option<Position>,
                        center: Option < Position >,
                    }
                },
            ),
            [
                "`origin` has the same component type as `position`: an object type has one \
                 component of each type",
                "`center` has the same component type as `position`: an object type has one \
                 component of each type",
            ]
        );
    }

    #[test]
    fn every_error_is_reported() {
        assert_eq!(
            errors(
                quote! { container_name },
                quote! {
                    struct Crate<T> where T: Copy {
                        #[tracked(always)]
                        content: T,
                        #[tracked]
                        #[tracked]
                        position: Position,
                    }
                },
            ),
            [
                "unknown argument: container_name",
                "an object type can't have generic parameters",
                "an object type can't have a `where` clause",
                "`#[tracked]` takes no arguments",
                "`#[tracked]` is given twice",
            ]
        );
        assert_eq!(
            errors(quote! {}, quote! { struct Crate<T>(T); }),
            [
                "an object type can't have generic parameters",
                "expected struct with named fields",
            ]
        );
    }
}
