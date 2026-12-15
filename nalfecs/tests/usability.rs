//! The conveniences around the core API: building a `Container` by object
//! type, default container names, and removing by index alone.
//!
//! Denies missing documentation, so the code `#[nalfecs::object]` generates
//! for public objects is documented enough for crates that do.
#![deny(missing_docs)]

use nalfecs::{Container, ObjectIndex};

/// Where an object is.
#[derive(Debug, PartialEq)]
pub struct Position(pub i32);
/// How much health it has.
#[derive(Debug, PartialEq)]
pub struct Health(pub i32);

/// Stored in a `UnitContainer`: the default name.
#[nalfecs::object]
pub struct Unit {
    position: Position,
    #[track_changes]
    health: Health,
}

/// Stored in a `CrateContainer`: the default name of a generic object.
#[nalfecs::object]
pub struct Crate<T> {
    position: Position,
    contents: T,
}

fn container() -> Container {
    Container::builder()
        .with::<Unit>()
        .with::<Crate<u32>>()
        .build()
}

fn unit(position: i32, health: i32) -> Unit {
    Unit {
        position: Position(position),
        health: Health(health),
    }
}

fn positions(container: &Container) -> Vec<i32> {
    let mut positions: Vec<i32> =
        container.component_iter::<Position, _>(|positions| positions.map(|p| p.0).collect());
    positions.sort();
    positions
}

#[test]
fn the_builder_stores_the_object_types_it_is_given() {
    let container = container();
    container.deferred(|deferred| {
        deferred.add(unit(1, 10)).unwrap();
        deferred
            .add(Crate {
                position: Position(2),
                contents: 7u32,
            })
            .unwrap();
        let error = deferred
            .add(Crate {
                position: Position(3),
                contents: "not stored",
            })
            .unwrap_err();
        assert_eq!(error.into_object().contents, "not stored");
    });
    assert_eq!(positions(&container), [1, 2]);

    // The default names are the generated types' names.
    let _: UnitContainer = UnitContainer::new();
    let _: CrateContainer<u32> = CrateContainer::new();
}

#[test]
#[should_panic(expected = "was passed to `Container::new` more than once")]
fn the_builder_rejects_an_object_type_given_twice() {
    let _ = Container::builder().with::<Unit>().with::<Unit>().build();
}

#[test]
fn objects_are_removed_by_index_whatever_their_type() {
    let container = container();
    let (unit, crate_) = container.deferred(|deferred| {
        let unit = deferred.add(unit(1, 10)).unwrap();
        let crate_ = deferred
            .add(Crate {
                position: Position(2),
                contents: 7u32,
            })
            .unwrap();
        (unit, crate_)
    });

    // Targets of mixed object types, as a game keeps them.
    let targets: [ObjectIndex; 2] = [unit, crate_];
    container.deferred(|deferred| {
        for target in targets {
            assert!(deferred.remove(target));
        }
    });
    assert_eq!(positions(&container), []);
    container.deferred(|deferred| {
        assert!(!deferred.remove(unit), "already removed");
    });

    // An index of another `Container` removes nothing there.
    let other = Container::builder().with::<Unit>().build();
    let foreign = other.deferred(|deferred| deferred.add(self::unit(5, 5)).unwrap());
    container.deferred(|deferred| assert!(!deferred.remove(foreign)));
    assert_eq!(positions(&other), [5]);
}
