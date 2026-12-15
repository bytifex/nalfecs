//! `Container::with_world`: exclusive access, with views that take no lock.

use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, Ordering},
};

use nalfecs::{Container, ObjectContainer, ObjectIndex, WouldBlock, type_descriptors};

#[derive(Debug, PartialEq)]
pub struct Pos(pub i32);
#[derive(Debug, PartialEq)]
pub struct Vel(pub i32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    #[track_changes]
    pos: Pos,
    vel: Vel,
}

/// Has no `Vel`.
#[nalfecs::object(container_name = "WallContainer")]
pub struct Wall {
    pos: Pos,
}

fn container() -> Container {
    Container::new([
        Box::new(BallContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(WallContainer::new()) as Box<dyn ObjectContainer>,
    ])
}

fn balls(container: &Container, n: i32) -> Vec<ObjectIndex> {
    container.deferred(|deferred| {
        (0..n)
            .map(|i| {
                deferred
                    .add(Ball {
                        pos: Pos(i),
                        vel: Vel(10),
                    })
                    .unwrap()
            })
            .collect()
    })
}

fn positions(container: &Container) -> Vec<i32> {
    let mut positions: Vec<i32> =
        container.component_iter::<Pos, _>(|positions| positions.map(|pos| pos.0).collect());
    positions.sort_unstable();
    positions
}

/// Views of the world read and write like ordinary views, one per lookup
/// or one for many.
#[test]
fn views_of_the_world_read_and_write() {
    let container = container();
    let balls = balls(&container, 3);
    let wall = container.deferred(|deferred| deferred.add(Wall { pos: Pos(100) }).unwrap());
    let movement = container.view_descriptor(type_descriptors!(<track mut Pos, Vel>));
    let all_positions = container.view_descriptor(type_descriptors!(<Pos>));

    let seen = container.with_world(|world| {
        for &ball in &balls {
            let mut view = world.view(&movement);
            let (mut pos, vel) =
                nalfecs::container_get!(<track mut Pos, Vel>, &mut view, ball).unwrap();
            let moved = Pos(pos.0 + vel.0);
            pos.set(moved);
        }
        // The walls have no `Vel`: not in a view that needs it.
        let mut view = world.view(&movement);
        assert!(nalfecs::container_get!(<track mut Pos, Vel>, &mut view, wall).is_none());
        drop(view);

        let mut view = world.view(&all_positions);
        let mut seen: Vec<i32> = nalfecs::container_iter!(<Pos>, &mut view)
            .map(|(_, pos)| pos.0)
            .collect();
        seen.sort_unstable();
        seen
    });
    assert_eq!(seen, [10, 11, 12, 100]);
    assert_eq!(positions(&container), [10, 11, 12, 100]);
}

/// Writes through a world view are recorded for change detection.
#[test]
fn changes_through_the_world_are_detected() {
    let container = container();
    let balls = balls(&container, 3);
    // With `Vel`, only the balls: the walls' `Pos` is not tracked.
    let changed = container.view_descriptor(type_descriptors!(<changed Pos, Vel>));
    let since = container.lock_view(&changed).change_tick();
    let writing = container.view_descriptor(type_descriptors!(<track mut Pos>));

    container.with_world(|world| {
        let mut view = world.view(&writing);
        let (mut pos,) = nalfecs::container_get!(<track mut Pos>, &mut view, balls[1]).unwrap();
        pos.set(Pos(-1));
    });

    let mut view = container.lock_view(&changed).with_since(since);
    let found: Vec<i32> = nalfecs::container_iter!(<changed Pos, Vel>, &mut view)
        .map(|(_, pos, _)| pos.0)
        .collect();
    assert_eq!(found, [-1]);
    assert!(view.change_tick() > since);
}

/// Operations committed before are applied first; those committed during
/// it wait until it is released.
#[test]
fn deferred_operations_and_the_world() {
    let container = container();
    let _ = balls(&container, 2);
    let pos = container.view_descriptor(type_descriptors!(<Pos>));

    let (during, added) = container.with_world(|world| {
        let mut view = world.view(&pos);
        let before = nalfecs::container_iter!(<Pos>, &mut view).count();
        drop(view);
        // Queuing never waits, but applying does: the world holds the locks.
        let added = container.deferred(|deferred| {
            deferred
                .add(Ball {
                    pos: Pos(7),
                    vel: Vel(0),
                })
                .unwrap()
        });
        let mut view = world.view(&pos);
        assert_eq!(nalfecs::container_iter!(<Pos>, &mut view).count(), before);
        (before, added)
    });
    assert_eq!(during, 2);
    assert_eq!(container.pending_operations::<Ball>().unwrap(), 1);

    let mut view = container.lock_view(&pos);
    assert!(nalfecs::container_get!(<Pos>, &mut view, added).is_some());
}

/// Locking a view inside it would wait for the world forever: it panics.
#[test]
#[should_panic(expected = "while this thread holds a component view")]
fn locking_a_view_inside_the_world_panics() {
    let container = container();
    let pos = container.view_descriptor(type_descriptors!(<Pos>));
    container.with_world(|_world| {
        let _view = container.lock_view(&pos);
    });
}

/// Other threads wait for the world: their tries fail while it is held.
#[test]
fn the_world_excludes_the_views_of_other_threads() {
    let container = Arc::new(container());
    let _ = balls(&container, 1);
    let held = Arc::new(Barrier::new(2));
    let release = Arc::new(AtomicBool::new(false));

    let holder = {
        let (container, held, release) = (container.clone(), held.clone(), release.clone());
        std::thread::spawn(move || {
            container.with_world(|_world| {
                held.wait();
                while !release.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
            });
        })
    };
    held.wait();
    let pos = container.view_descriptor(type_descriptors!(<Pos>));
    assert!(matches!(container.try_lock_view(&pos), Err(WouldBlock)));
    release.store(true, Ordering::Release);
    holder.join().unwrap();
    assert!(container.try_lock_view(&pos).is_ok());
}
