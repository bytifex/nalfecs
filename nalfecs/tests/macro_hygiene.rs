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

        let index = {
            for id in 0..3 {
                let _ = container.add_later(Bx {
                    pos: super::Pos(id),
                    r#type: super::Kind(id * 10),
                });
            }
            container
                .add_later(Bx {
                    pos: super::Pos(7),
                    r#type: super::Kind(70),
                })
                .unwrap()
        };

        let view_desc =
            container.view_descriptor(::nalfecs::type_descriptors!(<super::Pos, mut super::Kind>));
        container.write(&view_desc, |view| {
            // Variables named like the macros' own locals.
            let iter = 0;
            let containers = 0;
            let component_index = 0;
            let count = ::nalfecs::container_iter!(<super::Pos, mut super::Kind>, view)
                .filter(|(_, pos, kind)| kind.0 == pos.0 * 10 + iter + containers + component_index)
                .count();

            let object_index = index;
            let found =
                ::nalfecs::container_get!(<super::Pos, mut super::Kind>, view, object_index)
                    .map(|(pos, kind)| (pos.0, kind.0));

            (count, found)
        })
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

/// Constants named like the generated code's variables: an identifier
/// pattern naming a constant matches it instead of binding, so the generated
/// variables must not be called like this.
mod constants_named_like_generated_variables {
    #![allow(dead_code, non_upper_case_globals)]

    const container: u8 = 0;
    const token: u8 = 0;
    const mode: u8 = 0;
    const index: u8 = 0;
    const object: u8 = 0;
    const operation: u8 = 0;
    const position: u8 = 0;
    const removed: u8 = 0;
    const locked: u8 = 0;
    const id: u8 = 0;
    const access: u8 = 0;
    const exists: u8 = 0;
    const view: u8 = 0;
    const object_index: u8 = 0;
    const object_container_view: u8 = 0;
    const object_container_index: u8 = 0;
    const containers: u8 = 0;
    const present: u8 = 0;
    const container_0: u8 = 0;
    const container_1: u8 = 0;
    const component_0: u8 = 0;
    const component_1: u8 = 0;

    pub struct Pos(pub u32);
    pub struct Vel(pub u32);

    #[::nalfecs::object(container_name = BallContainer)]
    pub struct Ball {
        pos: Pos,
        vel: Vel,
    }

    #[test]
    fn every_macro_still_works() {
        let world = ::nalfecs::Container::new([
            Box::new(BallContainer::new()) as Box<dyn ::nalfecs::ObjectContainer>
        ]);
        let ball = world
            .add_later(Ball {
                pos: Pos(1),
                vel: Vel(2),
            })
            .unwrap();

        let desc = world.view_descriptor(::nalfecs::type_descriptors!(<mut Pos, ?Vel>));
        world.write(&desc, |v| {
            for (_, p, q) in ::nalfecs::container_iter!(<mut Pos, ?Vel>, v) {
                p.0 += q.map_or(0, |q| q.0);
            }
            let found = ::nalfecs::container_get!(<mut Pos, ?Vel>, v, ball).map(|(p, _)| p.0);
            assert_eq!(found, Some(3));
            for part in v.object_container_views_mut() {
                for (p, _) in ::nalfecs::object_container_iter!(<mut Pos, ?Vel>, part) {
                    p.0 += 1;
                }
            }
        });
        let reading = world.view_descriptor(::nalfecs::type_descriptors!(<Pos, ?Vel>));
        let mut v = world.lock_view(&reading);
        for (handle, p, _) in ::nalfecs::container_iter!(<Pos, ?Vel>, &mut v) {
            p.update_later(|p| p.0 += 1);
            assert_eq!(handle.index(), ball);
        }
        drop(v);

        let positions = world.view_descriptor(::nalfecs::type_descriptors!(<Pos>));
        let removals = world.subscribe_to_removals(&positions);
        world.remove_later(ball);
        let gone = removals.drain();
        let read: Vec<_> = ::nalfecs::removed_iter!(<Pos, ?Vel>, &gone)
            .map(|(_, p, q)| (p.0, q.map(|q| q.0)))
            .collect();
        assert_eq!(read, [(5, Some(2))]);
    }
}
