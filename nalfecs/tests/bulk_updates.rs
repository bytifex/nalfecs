//! `Container::update_all_later`: one closure, applied to every object of the
//! object types a view descriptor covers, when their queued operations are
//! applied.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use nalfecs::{ChangeTick, Container, ObjectIndex};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(pub i64);
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Velocity(pub i64);
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(pub i64);

#[nalfecs::object]
pub struct Ball {
    #[track_changes]
    position: Position,
    velocity: Velocity,
}

/// Has no velocity.
#[nalfecs::object]
pub struct Wall {
    position: Position,
    health: Health,
}

fn container() -> Container {
    Container::builder().with::<Ball>().with::<Wall>().build()
}

fn ball(position: i64, velocity: i64) -> Ball {
    Ball {
        position: Position(position),
        velocity: Velocity(velocity),
    }
}

fn positions(container: &Container) -> Vec<i64> {
    let mut positions: Vec<i64> =
        container.component_iter::<Position, _>(|positions| positions.map(|p| p.0).collect());
    positions.sort();
    positions
}

#[test]
fn updates_every_object_of_the_covered_types() {
    let container = container();
    for (position, velocity) in [(0, 1), (10, 2), (20, 3)] {
        container.add_later(ball(position, velocity)).unwrap();
    }
    container
        .add_later(Wall {
            position: Position(100),
            health: Health(1),
        })
        .unwrap();

    let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    container.update_all_later(&movement, |(_ball, mut position, velocity)| {
        position.change().0 += velocity.0;
    });
    // Walls have no velocity: not covered.
    assert_eq!(positions(&container), [1, 12, 23, 100]);
}

#[test]
fn optional_components_and_several_object_types() {
    let container = container();
    container.add_later(ball(0, 5)).unwrap();
    container
        .add_later(Wall {
            position: Position(100),
            health: Health(1),
        })
        .unwrap();

    let everything =
        container.view_descriptor(nalfecs::type_descriptors!(<mut Position, ?Velocity>));
    container.update_all_later(&everything, |(_object, mut position, velocity)| {
        position.change().0 += velocity.map_or(1000, |velocity| velocity.0);
    });
    assert_eq!(positions(&container), [5, 1100]);
}

#[test]
fn the_closure_gets_each_object_s_index() {
    let container = container();
    let first = container.add_later(ball(1, 0)).unwrap();
    let second = container.add_later(ball(2, 0)).unwrap();

    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    container.update_all_later(&reading, {
        let seen = seen.clone();
        move |(object, position): (ObjectIndex, &Position)| {
            seen.lock().unwrap().push((object, position.0));
        }
    });
    container.apply_pending();
    let mut seen = seen.lock().unwrap().clone();
    seen.sort_by_key(|(_, position)| *position);
    assert_eq!(seen, [(first, 1), (second, 2)]);
}

/// Only the components the closure writes are recorded as changed;
/// `set_if_changed` records nothing if the value stays the same.
#[test]
fn only_written_components_are_changed() {
    let container = container();
    for (position, velocity) in [(0, 0), (10, 1), (20, 0)] {
        container.add_later(ball(position, velocity)).unwrap();
    }
    // Balls only: walls do not track their position.
    let changed =
        container.view_descriptor(nalfecs::type_descriptors!(<changed Position, Velocity>));
    let since = container.lock_view(&changed).change_tick();
    let changed_since = |since: ChangeTick| {
        let mut view = container.lock_view(&changed).with_since(since);
        let mut found: Vec<i64> = nalfecs::container_iter!(<changed Position, Velocity>, &mut view)
            .map(|(_, position, _)| position.0)
            .collect();
        found.sort();
        (found, view.change_tick())
    };
    assert_eq!(changed_since(since).0, []);

    let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    container.update_all_later(&movement, |(_ball, mut position, velocity)| {
        // Reading does not count; only the moving ball is written.
        if velocity.0 != 0 {
            position.change().0 += velocity.0;
        }
    });
    let (found, since) = changed_since(since);
    assert_eq!(found, [11]);

    container.update_all_later(&movement, |(_ball, mut position, _velocity)| {
        // The same value: not a change.
        let unchanged = Position(position.0);
        assert!(!position.set_if_changed(unchanged));
    });
    let (found, since) = changed_since(since);
    assert_eq!(found, []);

    container.update_all_later(&movement, |(_ball, mut position, _velocity)| {
        let snapped = Position(position.0 / 10 * 10);
        position.set_if_changed(snapped);
    });
    // Only 11 became something else (10).
    assert_eq!(changed_since(since).0, [10]);
}

/// A bulk update is applied in order with the other queued operations: it
/// sees the objects added before it, not those removed before it, and the
/// per-object writes made before it.
#[test]
fn applied_in_order_with_other_operations() {
    let container = container();
    let removed = container.add_later(ball(1, 0)).unwrap();
    container.add_later(ball(2, 0)).unwrap();
    container.apply_pending();

    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let mut view = container.lock_view(&reading);
    for (_ball, position) in nalfecs::container_iter!(<Position>, &mut view) {
        position.update_later(|position| position.0 *= 100);
    }
    // Queued behind the view's writes, which are committed when it is
    // dropped.
    drop(view);
    container.remove_later(removed);
    container.add_later(ball(3, 0)).unwrap();
    let doubling = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    container.update_all_later(&doubling, |(_ball, mut position)| position.change().0 *= 2);
    container.add_later(ball(4, 0)).unwrap();

    // 1 was removed, 2 written by the view then doubled, 3 added before the
    // update, 4 after.
    assert_eq!(positions(&container), [4, 6, 400]);
}

#[test]
fn a_panicking_update_stops_its_objects_and_is_resumed() {
    let container = container();
    for position in [1, 2, 3] {
        container.add_later(ball(position, 0)).unwrap();
    }
    container
        .add_later(Wall {
            position: Position(100),
            health: Health(1),
        })
        .unwrap();
    container.apply_pending();

    let all = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    container.update_all_later(&all, |(_object, mut position)| {
        if position.0 == 100 {
            panic!("boom");
        }
        position.change().0 += 1;
    });
    let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        container.apply_pending();
    }));
    assert!(applied.is_err(), "the panic is resumed");
    // The balls' batch did not panic; the wall's stopped at the wall.
    assert_eq!(positions(&container), [2, 3, 4, 100]);
    assert_eq!(container.pending_operations::<Ball>().unwrap(), 0);
}

/// The closure is shared between the object types, and runs once per
/// object, whichever thread applies it.
#[test]
fn runs_once_per_object() {
    let container = container();
    for position in 0..10 {
        container.add_later(ball(position, 0)).unwrap();
    }
    for position in 0..5 {
        container
            .add_later(Wall {
                position: Position(position),
                health: Health(1),
            })
            .unwrap();
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let all = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    container.update_all_later(&all, {
        let calls = calls.clone();
        move |_| {
            calls.fetch_add(1, Ordering::Relaxed);
        }
    });
    std::thread::scope(|scope| {
        scope.spawn(|| container.apply_pending());
    });
    assert_eq!(calls.load(Ordering::Relaxed), 15);
    container.apply_pending();
    assert_eq!(calls.load(Ordering::Relaxed), 15);
}

/// Queued from a task while threads keep reading: it gets through, like any
/// queued operation.
#[test]
fn a_task_s_bulk_update_gets_through_overlapping_readers() {
    let container = container();
    container.add_later(ball(0, 1)).unwrap();
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let view = container.lock_view(&reading);
                    std::thread::sleep(Duration::from_micros(100));
                    drop(view);
                }
            });
        }
        std::thread::sleep(Duration::from_millis(20));
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                container.update_all_later(&movement, |(_ball, mut position, velocity)| {
                    position.change().0 += velocity.0;
                });
            });
        let started = std::time::Instant::now();
        while positions(&container) != [1] {
            assert!(started.elapsed() < Duration::from_secs(5), "never applied");
        }
        stop.store(true, Ordering::Relaxed);
    });
}
