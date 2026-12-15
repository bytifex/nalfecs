//! `Container::component_iter` and `component_iter_mut` over many object
//! types, and deferred scopes changing many object types: beyond the ones
//! they keep without allocating.

use nalfecs::{Container, ObjectContainer};

#[derive(Debug, PartialEq)]
pub struct Pos(pub u32);

macro_rules! object_types {
    ($($object:ident => $container:ident),* $(,)?) => {
        $(
            #[nalfecs::object(container_name = $container)]
            pub struct $object {
                pos: Pos,
            }
        )*

        fn container() -> Container {
            Container::new([$(Box::new($container::new()) as Box<dyn ObjectContainer>),*])
        }

        /// One scope adding `per_type` objects of every type: it changes
        /// every object type.
        fn add_to_every_type(container: &Container, per_type: u32) {
            container.deferred(|deferred| {
                for i in 0..per_type {
                    $(let _ = deferred.add($object { pos: Pos(i) }).unwrap();)*
                }
            });
        }
    };
}

object_types!(
    A => AContainer,
    B => BContainer,
    C => CContainer,
    D => DContainer,
    E => EContainer,
    F => FContainer,
);

#[test]
fn iterates_every_object_type() {
    let container = container();
    add_to_every_type(&container, 3);

    let count = container.component_iter::<Pos, _>(|positions| positions.count());
    assert_eq!(count, 6 * 3);
    let sum: u32 = container.component_iter::<Pos, _>(|positions| positions.map(|pos| pos.0).sum());
    assert_eq!(sum, 6 * (1 + 2));

    container.component_iter_mut::<Pos, _>(|positions| {
        for pos in positions {
            pos.0 += 10;
        }
    });
    let sum: u32 = container.component_iter::<Pos, _>(|positions| positions.map(|pos| pos.0).sum());
    assert_eq!(sum, 6 * (10 + 11 + 12));
}

/// `fold` (and so `for_each`, `sum`, ...) after `next` continues where
/// `next` stopped.
#[test]
fn fold_continues_after_next() {
    let container = container();
    add_to_every_type(&container, 2);

    let (first, rest) = container.component_iter::<Pos, _>(|mut positions| {
        let first = positions.next().unwrap().0;
        (first, positions.fold(0, |count, _| count + 1))
    });
    assert_eq!(first, 0);
    assert_eq!(rest, 6 * 2 - 1);

    let rest = container.component_iter_mut::<Pos, _>(|mut positions| {
        let _ = positions.next();
        let _ = positions.next();
        let _ = positions.next();
        let mut rest = 0;
        positions.for_each(|pos| {
            pos.0 = 100;
            rest += 1;
        });
        rest
    });
    assert_eq!(rest, 6 * 2 - 3);
    let hundreds = container
        .component_iter::<Pos, _>(|positions| positions.filter(|pos| pos.0 == 100).count());
    assert_eq!(hundreds, 6 * 2 - 3);
}

#[test]
fn an_empty_container_iterates_nothing() {
    let container = container();
    assert_eq!(
        container.component_iter::<Pos, _>(|positions| positions.count()),
        0
    );
    assert_eq!(
        container.component_iter_mut::<Pos, _>(|positions| positions.count()),
        0
    );
}
