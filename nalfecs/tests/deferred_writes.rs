//! Views read, and write later: `set_later`, `update_later` and
//! `remove_later` on the handles a view hands out, `add_later` on the
//! container. The writes are applied between two accesses, and neither
//! writers nor readers starve (see `docs/design/deferred-writes.md`).

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nalfecs::Container;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(pub i64);
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(pub i64);

#[nalfecs::object]
pub struct Ball {
    position: Position,
}

#[nalfecs::object]
pub struct Enemy {
    #[track_changes]
    health: Health,
    position: Position,
}

fn container() -> Container {
    Container::builder().with::<Ball>().with::<Enemy>().build()
}

fn positions(container: &Container) -> Vec<i64> {
    let mut positions = container
        .component_iter::<Position, _>(|positions| positions.map(|p| p.0).collect::<Vec<_>>());
    positions.sort();
    positions
}

fn healths(container: &Container) -> Vec<i64> {
    container.component_iter::<Health, _>(|healths| healths.map(|h| h.0).collect())
}

#[test]
fn writes_apply_once_the_view_is_dropped() {
    let container = container();
    for x in [1, 2] {
        container
            .add_later(Ball {
                position: Position(x),
            })
            .unwrap();
    }
    let balls = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let mut view = container.lock_view(&balls);
    for (_, position) in nalfecs::container_iter!(<Position>, &mut view) {
        position.set_later(Position(position.0 * 10));
        // The view sees the values as they were when it was locked.
        assert!(position.0 < 10);
    }
    drop(view);
    assert_eq!(positions(&container), [10, 20]);
}

#[test]
fn updates_see_the_value_as_it_is_then() {
    let container = container();
    let enemy = container
        .add_later(Enemy {
            health: Health(10),
            position: Position(0),
        })
        .unwrap();
    let healths_view = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
    let mut view = container.lock_view(&healths_view);
    // Two hits in one loop: `set_later` from the value read would lose one.
    for damage in [3, 3] {
        let (health,) = nalfecs::container_get!(<Health>, &mut view, enemy).unwrap();
        health.update_later(move |health| health.0 -= damage);
    }
    drop(view);
    assert_eq!(healths(&container), [4]);
}

#[test]
fn writes_apply_in_the_order_they_were_made_across_views() {
    let container = container();
    container
        .add_later(Ball {
            position: Position(1),
        })
        .unwrap();
    let balls = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let (mut first, mut second) = container.lock_view((&balls, &balls));
    for (_, position) in nalfecs::container_iter!(<Position>, &mut first) {
        position.update_later(|position| position.0 += 1);
        position.set_later(Position(5));
        position.update_later(|position| position.0 *= 2);
    }
    for (_, position) in nalfecs::container_iter!(<Position>, &mut second) {
        position.update_later(|position| position.0 += 100);
    }
    // Committed in the order the views are dropped.
    drop(first);
    drop(second);
    assert_eq!(positions(&container), [110]);
}

#[test]
fn removals_and_adds_are_queued_too() {
    let container = container();
    let removed = container
        .subscribe_to_removals(&container.view_descriptor(nalfecs::type_descriptors!(<Position>)));
    for x in 0..4 {
        container
            .add_later(Ball {
                position: Position(x),
            })
            .unwrap();
    }
    assert_eq!(container.pending_operations::<Ball>().unwrap(), 4);
    let balls = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let mut view = container.lock_view(&balls);
    assert_eq!(container.pending_operations::<Ball>().unwrap(), 0);
    for (ball, position) in nalfecs::container_iter!(<Position>, &mut view) {
        if position.0 % 2 == 0 {
            ball.remove_later();
            // A view's writes are applied before its removals, so the
            // removed object carries them.
            position.update_later(|position| position.0 += 100);
        }
    }
    drop(view);
    assert_eq!(positions(&container), [1, 3]);
    let mut removed_positions: Vec<i64> = nalfecs::removed_iter!(<Position>, &removed.drain())
        .map(|(_, position)| position.0)
        .collect();
    removed_positions.sort();
    assert_eq!(removed_positions, [100, 102]);
}

#[test]
fn remove_later_by_index() {
    let container = container();
    let ball = container
        .add_later(Ball {
            position: Position(1),
        })
        .unwrap();
    container
        .add_later(Ball {
            position: Position(2),
        })
        .unwrap();
    container.remove_later(ball);
    // Twice, or after it is gone: nothing happens.
    container.remove_later(ball);
    assert_eq!(positions(&container), [2]);
    container.remove_later(ball);
    assert_eq!(positions(&container), [2]);
}

#[test]
fn a_write_to_an_object_that_moved_reaches_it() {
    let container = container();
    let first = container
        .add_later(Ball {
            position: Position(1),
        })
        .unwrap();
    container
        .add_later(Ball {
            position: Position(2),
        })
        .unwrap();
    container
        .add_later(Ball {
            position: Position(3),
        })
        .unwrap();
    let balls = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let mut view = container.lock_view(&balls);
    for (_, position) in nalfecs::container_iter!(<Position>, &mut view) {
        if position.0 == 3 {
            position.update_later(|position| position.0 += 30);
        }
    }
    // Removing the first ball moves the last one into its place, before
    // the view's write is applied.
    container.remove_later(first);
    drop(view);
    assert_eq!(positions(&container), [2, 33]);
}

#[test]
fn a_panicking_update_does_not_stop_the_other_writes() {
    let container = container();
    for x in [1, 2, 3] {
        container
            .add_later(Ball {
                position: Position(x),
            })
            .unwrap();
    }
    let balls = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let mut view = container.lock_view(&balls);
    for (_, position) in nalfecs::container_iter!(<Position>, &mut view) {
        if position.0 == 2 {
            position.update_later(|_| panic!("boom"));
        } else {
            position.update_later(|position| position.0 *= 10);
        }
    }
    drop(view);
    // The next access applies the writes, and gets the panic.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        container.apply_pending();
    }));
    assert!(result.is_err(), "the panic is resumed");
    assert_eq!(positions(&container), [2, 10, 30]);
}

/// Counts how many values were dropped.
#[derive(Clone)]
pub struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[nalfecs::object]
pub struct Holder {
    counted: Counted,
}

#[test]
fn replaced_values_are_dropped() {
    let drops = Arc::new(AtomicUsize::new(0));
    let container = Container::builder().with::<Holder>().build();
    container
        .add_later(Holder {
            counted: Counted(drops.clone()),
        })
        .unwrap();
    let held = container.view_descriptor(nalfecs::type_descriptors!(<Counted>));
    let mut view = container.lock_view(&held);
    for (_, counted) in nalfecs::container_iter!(<Counted>, &mut view) {
        counted.set_later(Counted(drops.clone()));
        counted.set_later(Counted(drops.clone()));
    }
    drop(view);
    container.apply_pending();
    assert_eq!(drops.load(Ordering::SeqCst), 2, "two values were replaced");
    drop(container);
    assert_eq!(drops.load(Ordering::SeqCst), 3);
}

#[test]
fn queued_writes_of_tracked_components_are_changes() {
    let container = container();
    container
        .add_later(Enemy {
            health: Health(10),
            position: Position(0),
        })
        .unwrap();
    let changed = container.view_descriptor(nalfecs::type_descriptors!(<changed Health>));
    let since = {
        let mut view = container.lock_view(&changed);
        assert_eq!(
            nalfecs::container_iter!(<changed Health>, &mut view).count(),
            1
        );
        view.change_tick()
    };
    let healths_view = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
    {
        let mut view = container.lock_view(&changed).with_since(since);
        assert_eq!(
            nalfecs::container_iter!(<changed Health>, &mut view).count(),
            0
        );
    }
    {
        let mut view = container.lock_view(&healths_view);
        for (_, health) in nalfecs::container_iter!(<Health>, &mut view) {
            health.update_later(|health| health.0 -= 1);
        }
    }
    let mut view = container.lock_view(&changed).with_since(since);
    let changed_healths: Vec<i64> = nalfecs::container_iter!(<changed Health>, &mut view)
        .map(|(_, health)| health.0)
        .collect();
    assert_eq!(changed_healths, [9]);
}

#[test]
fn write_in_place() {
    let container = container();
    container
        .add_later(Ball {
            position: Position(1),
        })
        .unwrap();
    let moving = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    let sum = container.write(&moving, |view| {
        nalfecs::container_iter!(<mut Position>, view)
            .map(|(_, position)| {
                position.0 += 1;
                position.0
            })
            .sum::<i64>()
    });
    assert_eq!(sum, 2);
    assert_eq!(positions(&container), [2]);
}

/// Reader threads keep the balls' positions locked in a loop, their views
/// overlapping. A write queued by a task still gets through: the readers
/// apply it before they lock again.
#[test]
fn queued_writes_get_through_overlapping_readers() {
    let container = container();
    container
        .add_later(Ball {
            position: Position(0),
        })
        .unwrap();
    let balls = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let view = container.lock_view(&balls);
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_micros(200) {
                        std::hint::spin_loop();
                    }
                    drop(view);
                }
            });
        }
        std::thread::sleep(Duration::from_millis(20));

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let started = Instant::now();
        runtime.block_on(async {
            let mut view = container.lock_view_async(&balls).await;
            for (_, position) in nalfecs::container_iter!(<Position>, &mut view) {
                position.set_later(Position(42));
            }
        });
        while positions(&container) != [42] {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "the queued write never got through"
            );
            std::thread::yield_now();
        }
        stop.store(true, Ordering::Relaxed);
    });
}

/// A thread queues writes in a loop. Readers still get in: they wait for
/// the batch they found, not for those queued after.
#[test]
fn readers_get_through_a_stream_of_writes() {
    let container = container();
    container
        .add_later(Ball {
            position: Position(0),
        })
        .unwrap();
    let balls = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                let mut view = container.lock_view(&balls);
                for (_, position) in nalfecs::container_iter!(<Position>, &mut view) {
                    position.update_later(|position| position.0 += 1);
                }
            }
        });
        std::thread::sleep(Duration::from_millis(20));

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            for _ in 0..100 {
                let read = tokio::time::timeout(Duration::from_secs(5), async {
                    let mut view = container.lock_view_async(&balls).await;
                    nalfecs::container_iter!(<Position>, &mut view).count()
                })
                .await;
                assert_eq!(read, Ok(1), "a task waiting to read never got in");
                tokio::task::yield_now().await;
            }
        });
        for _ in 0..100 {
            assert_eq!(container.component_iter::<Position, _>(|p| p.count()), 1);
        }
        stop.store(true, Ordering::Relaxed);
    });
    assert!(positions(&container)[0] > 0);
}
