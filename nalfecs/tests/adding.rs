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

use nalfecs::{Container, Guard, ObjectIndex, component_types, components};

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
    let guard = Guard::new();
    let descriptor = container.view_descriptor(component_types!(Size));
    let mut sizes = Vec::new();
    container
        .view(&guard, &descriptor)
        .for_each(|_index, components!(size)| sizes.push(size.0));
    sizes.sort_unstable();

    sizes
}

#[test]
fn try_add_stores_the_object_and_returns_its_index() {
    let mut guard = Guard::new();
    let container = container();

    let small = container
        .try_add(&mut guard, Asteroid { size: Size(1) })
        .expect("the container stores asteroids");
    let large = container
        .try_add(&mut guard, Asteroid { size: Size(9) })
        .expect("the container stores asteroids");

    let descriptor = container.view_descriptor(component_types!(Size));
    let view = container.view(&guard, &descriptor);
    let size_of = |index: ObjectIndex| view.get(index).map(|components!(size)| *size);
    assert_ne!(small, large);
    assert_eq!(size_of(small), Some(Size(1)));
    assert_eq!(size_of(large), Some(Size(9)));
}

#[test]
fn an_added_object_can_be_removed_by_its_index() {
    let mut guard = Guard::new();
    let container = container();
    let asteroid = container
        .try_add(&mut guard, Asteroid { size: Size(1) })
        .expect("the container stores asteroids");

    container.remove_later(&guard, asteroid);

    assert!(sizes(&container).is_empty());
}

#[test]
fn both_adds_return_an_object_of_a_type_the_container_does_not_store() {
    let mut guard = Guard::new();
    let container = container();

    let not_added = container
        .try_add(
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
        .try_add_later(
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
fn try_add_later_stores_the_object_when_the_queue_is_applied() {
    let guard = Guard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));

    {
        let view = container.view(&guard, &descriptor);
        container
            .try_add_later(&guard, Asteroid { size: Size(1) })
            .expect("the container stores asteroids");

        // Nothing is applied while the guard has a view.
        assert_eq!(view.len(), 0);
    }

    assert_eq!(sizes(&container), [1]);
}

#[test]
fn objects_can_be_queued_while_iterating_and_in_a_bulk_update() {
    let mut guard = Guard::new();
    let container = container();
    for size in [4, 1] {
        container
            .try_add(&mut guard, Asteroid { size: Size(size) })
            .expect("the container stores asteroids");
    }
    let descriptor = container.view_descriptor(component_types!(Size));

    // Each asteroid gets a copy.
    container
        .view(&guard, &descriptor)
        .for_each(|_index, components!(size)| {
            container
                .try_add_later(&guard, Asteroid { size: *size })
                .expect("the container stores asteroids");
        });
    assert_eq!(sizes(&container), [1, 1, 4, 4]);

    // Each large asteroid splits in two: it shrinks, and a new one of its type is queued while
    // that type is locked for the bulk update.
    container.bulk_update_later(&guard, &descriptor, {
        let container = container.clone();
        // The update has no guard of its caller at hand.
        let guard = Guard::new();
        move |_index, components!(mut size)| {
            if size.0 > 1 {
                size.0 /= 2;
                container
                    .try_add_later(&guard, Asteroid { size: *size })
                    .expect("the container stores asteroids");
            }
        }
    });
    container.apply_pending(&mut guard);

    assert_eq!(sizes(&container), [1, 1, 2, 2, 2, 2]);
}

#[test]
fn a_queued_object_is_added_in_queue_order() {
    let guard = Guard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));
    let visited = Arc::new(Mutex::new(Vec::new()));
    let record_visits_later = || {
        let visited = Arc::clone(&visited);
        container.bulk_update_later(&guard, &descriptor, move |_index, components!(size)| {
            visited.lock().unwrap().push(size.0);
        });
    };

    {
        let _view = container.view(&guard, &descriptor);
        record_visits_later();
        container
            .try_add_later(&guard, Asteroid { size: Size(5) })
            .expect("the container stores asteroids");
        record_visits_later();
    }

    // Only the second bulk update found the asteroid.
    assert_eq!(*visited.lock().unwrap(), [5]);
}

#[test]
fn try_add_cannot_be_called_while_a_view_of_the_guard_exists() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/try_add_under_a_view.rs");
}

#[test]
#[should_panic(expected = "`try_add` can't be called while a view of the guard exists")]
fn try_add_panics_after_a_view_of_the_guard_was_leaked() {
    let mut guard = Guard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));

    // The asteroids stay locked for reading, so `try_add` would wait forever.
    std::mem::forget(container.view(&guard, &descriptor));
    let _ = container.try_add(&mut guard, Asteroid { size: Size(1) });
}

#[test]
#[should_panic(expected = "`try_add` can't be called while this thread applies queued operations")]
fn try_add_panics_in_a_queued_closure() {
    let mut guard = Guard::new();
    let container = container();
    container
        .try_add(&mut guard, Asteroid { size: Size(1) })
        .expect("the container stores asteroids");
    let descriptor = container.view_descriptor(component_types!(Size));

    container.bulk_update_later(&guard, &descriptor, {
        let container = container.clone();
        move |_index, components!(_size)| {
            let _ = container.try_add(&mut Guard::new(), Asteroid { size: Size(2) });
        }
    });
    container.apply_pending(&mut guard);
}

#[test]
fn try_add_waits_for_the_views_of_other_threads() {
    let mut guard = Guard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));
    let view_is_dropped = AtomicBool::new(false);

    thread::scope(|scope| {
        let (viewing_sender, viewing) = mpsc::channel();

        scope.spawn({
            let (container, descriptor, view_is_dropped) =
                (&container, &descriptor, &view_is_dropped);
            move || {
                let guard = Guard::new();
                let view = container.view(&guard, descriptor);
                viewing_sender.send(()).expect("the main thread waits");

                thread::sleep(Duration::from_millis(50));
                view_is_dropped.store(true, Ordering::SeqCst);
                drop(view);
            }
        });
        viewing.recv().expect("the other thread takes its view");

        container
            .try_add(&mut guard, Asteroid { size: Size(1) })
            .expect("the container stores asteroids");
        assert!(view_is_dropped.load(Ordering::SeqCst));
    });

    assert_eq!(sizes(&container), [1]);
}

#[test]
fn try_add_gets_in_while_views_overlap() {
    let container = container();
    let stop = Arc::new(AtomicBool::new(false));

    // With this many threads, some view of the asteroids exists at nearly every moment.
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let (container, stop) = (container.clone(), Arc::clone(&stop));
            thread::spawn(move || {
                let guard = Guard::new();
                let descriptor = container.view_descriptor(component_types!(Size));
                while !stop.load(Ordering::Relaxed) {
                    let _outer = container.view(&guard, &descriptor);
                    for _ in 0..4 {
                        black_box(container.view(&guard, &descriptor).len());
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
            let mut guard = Guard::new();
            for size in 0..100 {
                container
                    .try_add(&mut guard, Asteroid { size: Size(size) })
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

    assert!(added.is_ok(), "try_add was kept waiting by the views");
    assert_eq!(sizes(&container), (0..100).collect::<Vec<_>>());
}

#[test]
fn objects_added_by_several_threads_get_their_own_indices() {
    let container = container();

    let mut indices: Vec<ObjectIndex> = thread::scope(|scope| {
        let adders: Vec<_> = (0..4)
            .map(|thread| {
                let container = &container;
                scope.spawn(move || {
                    let mut guard = Guard::new();
                    (0..100)
                        .map(|n| {
                            container
                                .try_add(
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
