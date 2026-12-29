//! How often nalfecs allocates, counted with an allocator that counts per thread, so that
//! tests running at the same time don't disturb each other.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
};

use nalfecs::{
    Container, ObjectIndex, TaskGuard, component_types, components, view_descriptors, views,
};

struct CountingAllocator;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: every call is passed on to the system allocator unchanged.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // A thread that is shutting down has no counter any more.
        let _ = ALLOCATIONS.try_with(|allocations| allocations.set(allocations.get() + 1));

        // SAFETY: the caller upholds the contract of `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller upholds the contract of `GlobalAlloc::dealloc`.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// The number of allocations that `f` makes on this thread.
fn allocations(f: impl FnOnce()) -> usize {
    let before = ALLOCATIONS.get();
    f();
    ALLOCATIONS.get() - before
}

pub struct Position(i32);
pub struct Health(i32);

#[nalfecs::object]
pub struct Enemy {
    position: Position,
    health: Health,
}

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

/// A container with 100 enemies and 100 rocks, and the indices of the enemies.
fn container() -> (Container, Vec<ObjectIndex<Enemy>>) {
    let mut guard = TaskGuard::new();
    let container = Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Rock>()
        .build();

    let enemies = (0..100)
        .map(|seed| {
            container
                .add_blocking(
                    &mut guard,
                    Rock {
                        position: Position(seed),
                    },
                )
                .expect("the container stores rocks");
            container
                .add_blocking(
                    &mut guard,
                    Enemy {
                        position: Position(seed),
                        health: Health(seed),
                    },
                )
                .expect("the container stores enemies")
        })
        .collect();

    (container, enemies)
}

#[test]
fn views_allocate_nothing() {
    let mut guard = TaskGuard::new();
    let (container, enemies) = container();
    let positions = container.view_descriptor(component_types!(Position));
    let healths = container.view_descriptor(component_types!(Health, Position));

    let allocations = allocations(|| {
        let session = container.enter_blocking(&mut guard, view_descriptors!(&positions, &healths));
        let views!(view, nested) = session.views();
        let mut sum = 0;
        view.for_each(|_index, components!(position)| {
            // A view inside a view, of the same object type.
            nested.for_each(|_index, components!(health, _position)| sum += health.0);
            sum += position.0;
        });
        for enemy in &enemies {
            if let Some(components!(position)) = view.get(*enemy) {
                sum += position.0;
            }
        }
        black_box((sum, view.len()));
    });

    assert_eq!(allocations, 0);
}

#[test]
fn queued_operations_allocate_nothing_once_the_queue_has_grown() {
    let mut guard = TaskGuard::new();
    let (container, mut enemies) = container();
    let healths = container.view_descriptor(component_types!(Health));

    // 100 updates, 100 removals and 1 bulk update, and then 100 enemies in place of the
    // removed ones.
    let mut queue_and_apply = || {
        container
            .enter_blocking(&mut guard, &healths)
            .views()
            .for_each(|_index, components!(health)| {
                health.update_later(|health| health.0 += 1);
            });
        for enemy in enemies.drain(..) {
            container.remove_later(&guard, enemy);
        }
        container.bulk_update_later(&guard, &healths, |_index, components!(mut health)| {
            health.0 += 1
        });
        container.apply_pending_blocking(&mut guard);

        for seed in 0..100 {
            let enemy = container
                .add_blocking(
                    &mut guard,
                    Enemy {
                        position: Position(seed),
                        health: Health(seed),
                    },
                )
                .expect("the container stores enemies");
            enemies.push(enemy);
        }
    };

    // The memory of the queue and of the storage grows in the first rounds, and is kept.
    let rounds: Vec<usize> = (0..4).map(|_| allocations(&mut queue_and_apply)).collect();

    assert_eq!(rounds[3], 0, "allocations per round: {rounds:?}");
}

#[test]
fn a_removal_with_a_subscriber_allocates_once_for_the_object() {
    let mut guard = TaskGuard::new();
    let (container, mut enemies) = container();
    let mut removals = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");

    // 100 removals that the subscriber drains, and then 100 enemies in place of the removed
    // ones.
    let mut remove_and_drain = || {
        for enemy in enemies.drain(..) {
            container.remove_later(&guard, enemy);
        }
        container.apply_pending_blocking(&mut guard);
        assert_eq!(removals.drain().count(), 100);

        for seed in 0..100 {
            let enemy = container
                .add_blocking(
                    &mut guard,
                    Enemy {
                        position: Position(seed),
                        health: Health(seed),
                    },
                )
                .expect("the container stores enemies");
            enemies.push(enemy);
        }
    };

    // The memory of the queues grows in the first rounds, and is kept: the receiver and the
    // container hand the two buffers of the removals back and forth. What is left is the
    // shared object of each of the 100 removals.
    let rounds: Vec<usize> = (0..5).map(|_| allocations(&mut remove_and_drain)).collect();

    assert_eq!(rounds[4], 100, "allocations per round: {rounds:?}");
}
