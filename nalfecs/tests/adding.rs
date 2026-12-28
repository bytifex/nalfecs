use std::{
    hint::black_box,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use nalfecs::{Container, ObjectIndex, Session, TaskGuard, component_types, components};

/// How long a test waits for something that must happen before it fails.
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[nalfecs::object]
#[derive(Debug, PartialEq)]
pub struct Asteroid {
    size: Size,
}

#[nalfecs::object]
#[derive(Debug, PartialEq)]
pub struct Ship {
    position: Position,
}

/// A container that stores asteroids, and no ships.
fn container() -> Container {
    Container::builder().with_container_of::<Asteroid>().build()
}

/// The sizes of all asteroids, sorted.
fn sizes(container: &Container) -> Vec<i32> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Size));
    let mut sizes = Vec::new();
    container
        .enter_blocking(&mut guard, &descriptor)
        .views()
        .for_each(|_index, components!(size)| sizes.push(size.0));
    sizes.sort_unstable();

    sizes
}

#[test]
fn add_blocking_stores_the_object_and_returns_its_index() {
    let mut guard = TaskGuard::new();
    let container = container();

    let small = container
        .add_blocking(&mut guard, Asteroid { size: Size(1) })
        .expect("the container stores asteroids");
    let large = container
        .add_blocking(&mut guard, Asteroid { size: Size(9) })
        .expect("the container stores asteroids");

    let descriptor = container.view_descriptor(component_types!(Size));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let size_of = |index: ObjectIndex<Asteroid>| view.get(index).map(|components!(size)| *size);
    assert_ne!(small, large);
    assert_eq!(size_of(small), Some(Size(1)));
    assert_eq!(size_of(large), Some(Size(9)));
}

#[test]
fn an_added_object_can_be_removed_by_its_index() {
    let mut guard = TaskGuard::new();
    let container = container();
    let asteroid = container
        .add_blocking(&mut guard, Asteroid { size: Size(1) })
        .expect("the container stores asteroids");

    container.remove_later(&guard, asteroid);
    container.apply_pending_blocking(&mut guard);

    assert!(sizes(&container).is_empty());
}

#[test]
fn both_adds_return_an_object_of_a_type_the_container_does_not_store() {
    let mut guard = TaskGuard::new();
    let container = container();

    let not_added = container
        .add_blocking(
            &mut guard,
            Ship {
                position: Position(7),
            },
        )
        .expect_err("the container stores no ships");
    assert_eq!(
        not_added.object,
        Ship {
            position: Position(7)
        }
    );
    assert!(not_added.to_string().contains("Ship"));

    let not_added = container
        .add_later(
            &guard,
            Ship {
                position: Position(8),
            },
        )
        .expect_err("the container stores no ships");
    assert_eq!(
        not_added.object,
        Ship {
            position: Position(8)
        }
    );
}

#[test]
fn add_later_stores_the_object_when_the_queue_is_applied() {
    let mut guard = TaskGuard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        session
            .add_later(Asteroid { size: Size(1) })
            .expect("the container stores asteroids");

        // Nothing is applied during the session.
        assert_eq!(view.len(), 0);
    }

    assert_eq!(sizes(&container), [1]);
}

#[test]
fn objects_can_be_queued_while_iterating_and_in_a_bulk_update() {
    let mut guard = TaskGuard::new();
    let container = container();
    for size in [4, 1] {
        container
            .add_blocking(&mut guard, Asteroid { size: Size(size) })
            .expect("the container stores asteroids");
    }
    let descriptor = container.view_descriptor(component_types!(Size));

    // Each asteroid gets a copy.
    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        session.views().for_each(|_index, components!(size)| {
            session
                .add_later(Asteroid { size: *size })
                .expect("the container stores asteroids");
        });
    }
    assert_eq!(sizes(&container), [1, 1, 4, 4]);

    // Each large asteroid splits in two: it shrinks, and a new one of its type is queued while
    // that type is locked for the bulk update.
    container.bulk_update_later(&guard, &descriptor, {
        let container = container.clone();
        // The update has no guard of its caller at hand.
        let guard = TaskGuard::new();
        move |_index, components!(mut size)| {
            if size.0 > 1 {
                size.0 /= 2;
                container
                    .add_later(&guard, Asteroid { size: *size })
                    .expect("the container stores asteroids");
            }
        }
    });
    container.apply_pending_blocking(&mut guard);

    assert_eq!(sizes(&container), [1, 1, 2, 2, 2, 2]);
}

#[test]
fn a_queued_object_is_added_in_queue_order() {
    let mut guard = TaskGuard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));
    let visited = Arc::new(Mutex::new(Vec::new()));
    let record_visits_later = |session: &Session<_>| {
        let visited = Arc::clone(&visited);
        session.bulk_update_later(&descriptor, move |_index, components!(size)| {
            visited.lock().unwrap().push(size.0);
        });
    };

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let _view = session.views();
        record_visits_later(&session);
        session
            .add_later(Asteroid { size: Size(5) })
            .expect("the container stores asteroids");
        record_visits_later(&session);
    }

    // Only the second bulk update found the asteroid.
    assert_eq!(*visited.lock().unwrap(), [5]);
}

#[test]
fn add_blocking_cannot_be_called_during_a_session_of_the_guard() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/add_blocking_during_a_session.rs");
}

#[test]
#[should_panic(
    expected = "`add_blocking` can't be called while this thread applies queued operations"
)]
fn add_blocking_panics_in_a_queued_closure() {
    let mut guard = TaskGuard::new();
    let container = container();
    container
        .add_blocking(&mut guard, Asteroid { size: Size(1) })
        .expect("the container stores asteroids");
    let descriptor = container.view_descriptor(component_types!(Size));

    container.bulk_update_later(&guard, &descriptor, {
        let container = container.clone();
        move |_index, components!(_size)| {
            let _ = container.add_blocking(&mut TaskGuard::new(), Asteroid { size: Size(2) });
        }
    });
    container.apply_pending_blocking(&mut guard);
}

#[test]
fn add_many_blocking_stores_every_object_and_tells_its_index() {
    let mut guard = TaskGuard::new();
    let container = container();
    let first = container
        .add_blocking(&mut guard, Asteroid { size: Size(0) })
        .expect("the container stores asteroids");

    let mut indices = Vec::new();
    container
        .add_many_blocking(
            &mut guard,
            (1..=5).map(|size| Asteroid { size: Size(size) }),
            |index| indices.push(index),
        )
        .expect("the container stores asteroids");

    // The indices come in the order of the objects, and each is the index of its object.
    let descriptor = container.view_descriptor(component_types!(Size));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let size_of = |index: ObjectIndex<Asteroid>| view.get(index).map(|components!(size)| size.0);
    assert_eq!(
        indices
            .iter()
            .map(|index| size_of(*index))
            .collect::<Vec<_>>(),
        [Some(1), Some(2), Some(3), Some(4), Some(5)]
    );
    assert!(!indices.contains(&first));
    assert_eq!(view.len(), 6);
}

#[test]
fn add_many_blocking_of_nothing_stores_nothing() {
    let mut guard = TaskGuard::new();
    let container = container();

    let mut calls = 0;
    container
        .add_many_blocking(&mut guard, Vec::<Asteroid>::new(), |_index| calls += 1)
        .expect("the container stores asteroids");

    assert_eq!(calls, 0);
    assert!(sizes(&container).is_empty());
}

#[test]
fn add_many_blocking_fails_for_a_type_the_container_does_not_store() {
    let mut guard = TaskGuard::new();
    let container = container();
    let ships = [1, 2].map(|position| Ship {
        position: Position(position),
    });

    let mut calls = 0;
    let error = container
        .add_many_blocking(&mut guard, ships, |_index| calls += 1)
        .expect_err("the container stores no ships");

    assert!(error.object_type().ends_with("Ship"));
    assert_eq!(calls, 0);
}

#[test]
fn objects_can_be_queued_while_many_are_added() {
    let mut guard = TaskGuard::new();
    let mut queueing = TaskGuard::new();
    let container = container();

    // For each new asteroid a large one is queued, and stored when the queue is applied.
    container
        .add_many_blocking(
            &mut guard,
            (1..=3).map(|size| Asteroid { size: Size(size) }),
            |_index| {
                container
                    .add_later(&queueing, Asteroid { size: Size(10) })
                    .expect("the container stores asteroids");
            },
        )
        .expect("the container stores asteroids");

    container.apply_pending_blocking(&mut queueing);
    assert_eq!(sizes(&container), [1, 2, 3, 10, 10, 10]);
}

#[test]
#[should_panic(expected = "a session can't be entered while this thread applies queued operations")]
fn entering_a_session_while_many_are_added_panics() {
    let mut guard = TaskGuard::new();
    let container = container();

    let _ = container.add_many_blocking(&mut guard, [Asteroid { size: Size(1) }], |_index| {
        let mut other = TaskGuard::new();
        let _session = container.enter_blocking(&mut other, ());
    });
}

#[test]
#[should_panic(
    expected = "`add_blocking` can't be called while this thread applies queued operations"
)]
fn add_blocking_while_many_are_added_panics() {
    let mut guard = TaskGuard::new();
    let container = container();

    let _ = container.add_many_blocking(&mut guard, [Asteroid { size: Size(1) }], |_index| {
        let mut other = TaskGuard::new();
        let _ = container.add_blocking(&mut other, Asteroid { size: Size(2) });
    });
}

#[test]
fn a_panic_while_many_are_added_keeps_what_was_stored_and_unlocks() {
    let mut guard = TaskGuard::new();
    let container = container();

    let added = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut guard = TaskGuard::new();
        let _ = container.add_many_blocking(
            &mut guard,
            (1..=3).map(|size| Asteroid { size: Size(size) }),
            |_index| panic!("the caller's closure panics at the first object"),
        );
    }));

    assert!(added.is_err());
    // The object type is not left locked, and the thread is not left marked.
    container
        .add_blocking(&mut guard, Asteroid { size: Size(7) })
        .expect("the container stores asteroids");
    assert_eq!(sizes(&container), [1, 7]);
}

#[test]
fn add_blocking_waits_for_the_sessions_of_other_threads() {
    let mut guard = TaskGuard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));
    let view_is_dropped = AtomicBool::new(false);

    thread::scope(|scope| {
        let (viewing_sender, viewing) = mpsc::channel();

        scope.spawn({
            let (container, descriptor, view_is_dropped) =
                (&container, &descriptor, &view_is_dropped);
            move || {
                let mut guard = TaskGuard::new();
                let session = container.enter_blocking(&mut guard, descriptor);
                let _view = session.views();
                viewing_sender.send(()).expect("the main thread waits");

                thread::sleep(Duration::from_millis(50));
                view_is_dropped.store(true, Ordering::SeqCst);
                drop(session);
            }
        });
        viewing.recv().expect("the other thread takes its view");

        container
            .add_blocking(&mut guard, Asteroid { size: Size(1) })
            .expect("the container stores asteroids");
        assert!(view_is_dropped.load(Ordering::SeqCst));
    });

    assert_eq!(sizes(&container), [1]);
}

#[test]
fn add_blocking_gets_in_while_sessions_overlap() {
    let container = container();
    let stop = Arc::new(AtomicBool::new(false));

    // With this many threads, some session that reads the asteroids exists at nearly every
    // moment.
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let (container, stop) = (container.clone(), Arc::clone(&stop));
            thread::spawn(move || {
                let mut guard = TaskGuard::new();
                let descriptor = container.view_descriptor(component_types!(Size));
                while !stop.load(Ordering::Relaxed) {
                    let session = container.enter_blocking(&mut guard, &descriptor);
                    let _outer = session.views();
                    for _ in 0..4 {
                        black_box(session.views().len());
                    }
                }
            })
        })
        .collect();
    thread::sleep(Duration::from_millis(50));

    let (added_sender, added) = mpsc::channel();
    let adder = thread::spawn({
        let container = container.clone();
        move || {
            let mut guard = TaskGuard::new();
            for size in 0..100 {
                container
                    .add_blocking(&mut guard, Asteroid { size: Size(size) })
                    .expect("the container stores asteroids");
            }
            // The test may have given up waiting.
            let _ = added_sender.send(());
        }
    });

    let added = added.recv_timeout(TIMEOUT);
    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        reader.join().expect("a reader panicked");
    }
    adder.join().expect("the adder panicked");

    assert!(added.is_ok(), "add was kept waiting by the sessions");
    assert_eq!(sizes(&container), (0..100).collect::<Vec<_>>());
}

#[test]
fn objects_added_by_several_threads_get_their_own_indices() {
    let container = container();

    let mut indices: Vec<ObjectIndex<Asteroid>> = thread::scope(|scope| {
        let adders: Vec<_> = (0..4)
            .map(|thread| {
                let container = &container;
                scope.spawn(move || {
                    let mut guard = TaskGuard::new();
                    (0..100)
                        .map(|n| {
                            container
                                .add_blocking(
                                    &mut guard,
                                    Asteroid {
                                        size: Size(thread * 100 + n),
                                    },
                                )
                                .expect("the container stores asteroids")
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();

        adders
            .into_iter()
            .flat_map(|adder| adder.join().expect("an adder panicked"))
            .collect()
    });

    indices.sort_unstable();
    indices.dedup();
    assert_eq!(indices.len(), 400);
    assert_eq!(sizes(&container), (0..400).collect::<Vec<_>>());
}
