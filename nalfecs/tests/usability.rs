//! The conveniences around the core API: building a `Container` by object
//! type, default container names, one-shot component access, removing by
//! index alone, the exact length of `container_iter!`, and `Debug`.
//!
//! Denies missing documentation, so the code `#[nalfecs::object]` generates
//! for public objects is documented enough for crates that do.
#![deny(missing_docs)]

use nalfecs::{ChangeTick, Container, ObjectIndex};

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

#[test]
fn one_object_s_component_without_a_view() {
    let container = container();
    let unit = container.deferred(|deferred| deferred.add(unit(1, 10)).unwrap());
    let crate_ = container.deferred(|deferred| {
        deferred
            .add(Crate {
                position: Position(2),
                contents: 7u32,
            })
            .unwrap()
    });

    assert_eq!(container.component::<Position, _>(unit, |p| p.0), Some(1));
    assert_eq!(container.component::<u32, _>(crate_, |c| *c), Some(7));
    // The unit has no `u32`, the crate no `Health`.
    assert_eq!(container.component::<u32, _>(unit, |c| *c), None);
    assert_eq!(container.component_mut::<Health, _>(crate_, |h| h.0), None);

    assert_eq!(
        container.component_mut::<Position, _>(unit, |p| {
            p.0 += 5;
            p.0
        }),
        Some(6)
    );
    assert_eq!(container.component::<Position, _>(unit, |p| p.0), Some(6));

    // Gone once removed.
    container.deferred(|deferred| assert!(deferred.remove(unit)));
    assert_eq!(container.component::<Position, _>(unit, |p| p.0), None);

    // An index of another `Container` finds nothing.
    let other = Container::builder().with::<Unit>().build();
    let foreign = other.deferred(|deferred| deferred.add(self::unit(5, 5)).unwrap());
    assert_eq!(container.component::<Position, _>(foreign, |p| p.0), None);
}

#[test]
fn writing_a_tracked_component_without_a_view_records_the_change() {
    let container = container();
    let units: Vec<ObjectIndex> = container.deferred(|deferred| {
        (0..3)
            .map(|position| deferred.add(unit(position, 10)).unwrap())
            .collect()
    });
    let changed = container.view_descriptor(nalfecs::type_descriptors!(<changed Health>));
    let since = container.lock_view(&changed).change_tick();

    container.component_mut::<Health, _>(units[1], |health| health.0 -= 4);

    let mut view = container.lock_view(&changed).with_since(since);
    let healths: Vec<i32> = nalfecs::container_iter!(<changed Health>, &mut view)
        .map(|(_, health)| health.0)
        .collect();
    assert_eq!(healths, [6]);
    assert!(view.change_tick() > since);
    let _ = ChangeTick::START;
}

#[test]
fn container_iter_knows_its_length() {
    let container = container();
    container.deferred(|deferred| {
        for position in 0..5 {
            deferred.add(unit(position, 10)).unwrap();
        }
        for position in 0..3 {
            deferred
                .add(Crate {
                    position: Position(position),
                    contents: 0u32,
                })
                .unwrap();
        }
    });

    let desc = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let mut view = container.lock_view(&desc);
    assert_eq!(view.len(), 8);
    assert!(!view.is_empty());
    let mut iter = nalfecs::container_iter!(<Position>, &mut view);
    assert_eq!(iter.len(), 8);
    iter.next();
    assert_eq!(iter.size_hint(), (7, Some(7)));
    // `collect` can size its `Vec` up front.
    let rest: Vec<_> = iter.collect();
    assert_eq!(rest.len(), 7);
    drop(view);

    // With `changed` or `added`, only bounds are known.
    let added = container.view_descriptor(nalfecs::type_descriptors!(<added, Position>));
    let mut view = container.lock_view(&added);
    assert_eq!(
        nalfecs::container_iter!(<added, Position>, &mut view).count(),
        8
    );
}

/// The public types can be printed, so structs holding them can derive
/// `Debug`, and a view descriptor can be cloned.
#[test]
fn public_types_are_debug_and_descriptors_clone() {
    #[derive(Debug)]
    #[allow(dead_code, reason = "only printed")]
    struct Game {
        container: Container,
        positions: nalfecs::ComponentViewDescriptor<nalfecs::component_list!(<Position>)>,
    }

    let container = container();
    container.deferred(|deferred| {
        deferred.add(unit(1, 10)).unwrap();
    });
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let game = Game {
        container: container.clone(),
        positions: positions.clone(),
    };
    let printed = format!("{game:?}");
    assert!(printed.contains("UnitContainer"), "{printed}");
    assert!(printed.contains("read_only: true"), "{printed}");

    let mut view = container.lock_view(&game.positions);
    assert!(format!("{view:?}").contains("len: 1"));
    // Units and crates both have positions; only a unit was added.
    let parts: Vec<String> = view
        .object_container_views_mut()
        .map(|part| format!("{part:?}"))
        .collect();
    assert_eq!(parts.len(), 2);
    assert!(
        parts[0].contains("len: 1") && parts[1].contains("len: 0"),
        "{parts:?}"
    );
    drop(view);

    let removals = container.subscribe_to_removals(&positions);
    assert!(format!("{removals:?}").contains("received: 0"));
    container.deferred(|deferred| assert!(format!("{deferred:?}").contains("Deferred")));
    assert!(format!("{:?}", Container::builder().with::<Unit>()).contains("UnitContainer"));
    // The generated containers too, though `Unit` is not `Debug`.
    assert!(format!("{:?}", UnitContainer::new()).contains("UnitContainer"));
}
