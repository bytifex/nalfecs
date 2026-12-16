//! Queued writes couple readers and writers per component, not per object
//! type: a queue of writes is applied holding the object positions for
//! reading and only the components it changes, and only readers of those
//! wait for it. Adds and removes still need the whole object type.

use std::time::Duration;

use nalfecs::{Container, WouldBlock};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(pub i64);
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Velocity(pub i64);

#[nalfecs::object]
pub struct Ball {
    position: Position,
    velocity: Velocity,
}

fn container() -> Container {
    let container = Container::builder().with::<Ball>().build();
    container
        .add_later(Ball {
            position: Position(0),
            velocity: Velocity(1),
        })
        .unwrap();
    container.apply_pending();
    container
}

fn position_values(container: &Container) -> Vec<i64> {
    container.component_iter::<Position, _>(|positions| positions.map(|p| p.0).collect())
}

/// Queues a write of every position: a bulk update, which writes the
/// positions only, and queuing it takes no lock.
fn queue_a_position_write(container: &Container, delta: i64) {
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    container.update_all_later(&positions, move |(_, mut position)| {
        position.change().0 += delta;
    });
}

#[test]
fn readers_of_other_components_neither_wait_nor_block() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let velocities = container.view_descriptor(nalfecs::type_descriptors!(<Velocity>));

    // A view of the velocities is held while position writes are queued.
    let held = container.lock_view(&velocities);
    queue_a_position_write(&container, 10);

    // They are applied anyway: they lock the positions, not the velocities.
    assert_eq!(container.try_apply_pending(), Ok(()));
    assert_eq!(container.pending_operations::<Ball>().unwrap(), 0);
    drop(held);
    assert_eq!(position_values(&container), [10]);

    // A view of the positions keeps them from being applied, but a view of
    // the velocities does not wait for them.
    let held = container.lock_view(&positions);
    queue_a_position_write(&container, 5);
    assert!(container.try_lock_view(&velocities).is_ok());
    assert!(matches!(
        container.try_lock_view(&positions),
        Err(WouldBlock)
    ));
    drop(held);
    assert_eq!(position_values(&container), [15]);
}

#[test]
fn adds_and_removes_still_hold_every_reader() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let velocities = container.view_descriptor(nalfecs::type_descriptors!(<Velocity>));

    let held = container.lock_view(&positions);
    container
        .add_later(Ball {
            position: Position(100),
            velocity: Velocity(0),
        })
        .unwrap();
    // The add changes which objects there are: even velocities wait.
    assert!(matches!(
        container.try_lock_view(&velocities),
        Err(WouldBlock)
    ));
    drop(held);
    let mut view = container.try_lock_view(&velocities).unwrap();
    assert_eq!(nalfecs::container_iter!(<Velocity>, &mut view).count(), 2);
}

/// Once an add (or remove) is queued, the whole queue is applied together,
/// in order, holding every lock of the object type: the writes queued
/// before it wait for it too, and every reader waits for all of them.
#[test]
fn a_queued_add_takes_the_whole_queue_with_it() {
    let container = container();
    let velocities = container.view_descriptor(nalfecs::type_descriptors!(<Velocity>));

    let held = container.lock_view(&velocities);
    queue_a_position_write(&container, 1);
    container
        .add_later(Ball {
            position: Position(50),
            velocity: Velocity(0),
        })
        .unwrap();
    queue_a_position_write(&container, 1000);
    assert_eq!(container.try_apply_pending(), Err(WouldBlock));
    assert_eq!(container.pending_operations::<Ball>().unwrap(), 3);
    drop(held);
    let mut found = position_values(&container);
    found.sort();
    // The last write saw the added ball, the first one did not.
    assert_eq!(found, [1001, 1050]);
}

/// A bulk update only reads what it reads: views of it do not keep it from
/// being applied.
#[test]
fn bulk_updates_lock_what_they_read_for_reading() {
    let container = container();
    let velocities = container.view_descriptor(nalfecs::type_descriptors!(<Velocity>));
    let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));

    let held = container.lock_view(&velocities);
    container.update_all_later(&movement, |(_, mut position, velocity)| {
        position.change().0 += velocity.0;
    });
    assert_eq!(container.try_apply_pending(), Ok(()));
    drop(held);
    assert_eq!(position_values(&container), [1]);
}

/// A task holding a view of the velocities, awaiting a view of the
/// positions with writes queued on them: applying them does not need what
/// it holds, so it gets its view, instead of a deadlock being reported.
#[test]
fn no_deadlock_where_the_locks_do_not_overlap() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let velocities = container.view_descriptor(nalfecs::type_descriptors!(<Velocity>));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    let seen = local.block_on(&runtime, async {
        let task = tokio::task::spawn_local({
            let container = container.clone();
            async move {
                let _held = container.lock_view_async(&velocities).await;
                queue_a_position_write(&container, 7);
                tokio::task::yield_now().await;
                let mut view = container.lock_view_async(&positions).await;
                nalfecs::container_iter!(<Position>, &mut view)
                    .map(|(_, position)| position.0)
                    .collect::<Vec<_>>()
            }
        });
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("the task got its view")
            .expect("no deadlock was reported")
    });
    assert_eq!(seen, [7]);
}
