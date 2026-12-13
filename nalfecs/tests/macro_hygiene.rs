//! The generated code must work whatever names the calling crate defines,
//! and must report bad input as compile errors.

#[derive(Debug, PartialEq)]
pub struct Pos(pub u64);
#[derive(Debug, PartialEq)]
pub struct Kind(pub u64);

/// Redefines every name the generated code could pick up by accident.
mod shadowed {
    #![allow(dead_code, unused_macros, non_upper_case_globals, non_camel_case_types)]

    // A local module named like the crate.
    mod nalfecs {}

    // Common in applications, e.g. `type Result<T> = Result<T, MyError>`.
    type Result<T> = ::std::result::Result<T, ()>;
    type Option = ();
    struct Some;
    struct Ok;
    const None: () = ();
    trait Default {}
    fn drop() {}
    type Vec = ();
    macro_rules! matches {
        ($($tokens:tt)*) => {
            compile_error!("the generated code used the caller's `matches!`")
        };
    }
    macro_rules! assert_eq {
        ($($tokens:tt)*) => {
            compile_error!("the generated code used the caller's `assert_eq!`")
        };
    }

    // The bare identifier form of `container_name`, and a raw identifier
    // field.
    #[::nalfecs::object(container_name = BoxContainer)]
    pub(super) struct Bx {
        pub(super) pos: super::Pos,
        pub(super) r#type: super::Kind,
    }

    pub(super) fn run() -> (usize, ::std::option::Option<(u64, u64)>) {
        let container = ::nalfecs::Container::new([::std::boxed::Box::new(BoxContainer::new())
            as ::std::boxed::Box<dyn ::nalfecs::ObjectContainer>]);

        let index = container.deferred(|deferred| {
            for id in 0..3 {
                let _ = deferred.add(Bx {
                    pos: super::Pos(id),
                    r#type: super::Kind(id * 10),
                });
            }
            deferred
                .add(Bx {
                    pos: super::Pos(7),
                    r#type: super::Kind(70),
                })
                .unwrap()
        });

        let view_desc = container.view_descriptor(&[
            ::nalfecs::ComponentAccess::immutable::<super::Pos>(),
            ::nalfecs::ComponentAccess::mutable::<super::Kind>(),
        ]);
        let mut view = container.lock_view(&view_desc);

        // Variables named like the macros' own locals.
        let iter = 0;
        let containers = 0;
        let component_index = 0;
        let count = ::nalfecs::container_iter!(<super::Pos, mut super::Kind>, &mut view)
            .filter(|(_, pos, kind)| kind.0 == pos.0 * 10 + iter + containers + component_index)
            .count();

        let object_index = index;
        let found =
            ::nalfecs::container_get!(<super::Pos, mut super::Kind>, &mut view, object_index)
                .map(|(pos, kind)| (pos.0, kind.0));

        (count, found)
    }
}

#[test]
fn generated_code_ignores_names_defined_by_the_caller() {
    assert_eq!(shadowed::run(), (4, Some((7, 70))));
}

#[test]
#[should_panic(expected = "was passed to `Container::new` more than once")]
fn the_same_object_container_type_twice_panics() {
    #[nalfecs::object(container_name = "BallContainer")]
    struct Ball {
        _pos: Pos,
    }

    let _ = nalfecs::Container::new([
        Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
        Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
    ]);
}

#[test]
fn bad_input_is_a_compile_error() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/invalid_container_name.rs");
    tests.compile_fail("tests/ui/container_is_as_private_as_the_object.rs");
}
