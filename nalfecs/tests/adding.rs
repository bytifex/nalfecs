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

use nalfecs::{Container, ObjectContainer, ObjectIndex, component_types, components};

/// How long a test waits for something that must happen before it fails.
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[nalfecs::object(container_name = "AsteroidContainer")]
#[derive(Debug, PartialEq)]
pub struct Asteroid {
    size: Size,
}

#[nalfecs::object(container_name = "ShipContainer")]
#[derive(Debug, PartialEq)]
pub struct Ship {
    position: Position,
}

/// A container that stores asteroids, and no ships.
fn container() -> Container {
    Container::new([Box::new(AsteroidContainer::new()) as Box<dyn ObjectContainer>])
}

/// The sizes of all asteroids, sorted.
fn sizes(container: &Container) -> Vec<i32> {
    let descriptor = container.view_descriptor(component_types!(Size));
    let mut sizes: Vec<i32> = container
        .view(&descriptor)
        .iter()
        .map(|(_index, components!(size))| size.0)
        .collect();
    sizes.sort_unstable();

    sizes
}

#[test]
fn try_add_stores_the_object_and_returns_its_index() {
    let container = container();

    let small = container
        .try_add(Asteroid { size: Size(1) })
        .expect("the container stores asteroids");
    let large = container
        .try_add(Asteroid { size: Size(9) })
        .expect("the container stores asteroids");

    let descriptor = container.view_descriptor(component_types!(Size));
    let view = container.view(&descriptor);
    let size_of = |index: ObjectIndex| view.get(index).map(|components!(size)| *size);
    assert_ne!(small, large);
    assert_eq!(size_of(small), Some(Size(1)));
    assert_eq!(size_of(large), Some(Size(9)));
}

#[test]
fn an_added_object_can_be_removed_by_its_index() {
    let container = container();
    let asteroid = container
        .try_add(Asteroid { size: Size(1) })
        .expect("the container stores asteroids");

    container.remove_later(asteroid);

    assert_eq!(sizes(&container), []);
}

#[test]
fn both_adds_return_an_object_of_a_type_the_container_does_not_store() {
    let container = container();

    let not_added = container
        .try_add(Ship {
            position: Position(7),
        })
        .expect_err("the container stores no ships");
    assert_eq!(
        not_added.object,
        Ship {
            position: Position(7)
        }
    );
    assert!(not_added.to_string().contains("Ship"));

    let not_added = container
        .try_add_later(Ship {
            position: Position(8),
        })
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
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));

    {
        let view = container.view(&descriptor);
        container
            .try_add_later(Asteroid { size: Size(1) })
            .expect("the container stores asteroids");

        // Nothing is applied while this thread holds a view.
        assert_eq!(view.len(), 0);
    }

    assert_eq!(sizes(&container), [1]);
}

#[test]
fn objects_can_be_queued_while_iterating_and_in_a_bulk_update() {
    let container = container();
    for size in [4, 1] {
        container
            .try_add(Asteroid { size: Size(size) })
            .expect("the container stores asteroids");
    }
    let descriptor = container.view_descriptor(component_types!(Size));

    // Each asteroid gets a copy.
    for (_index, components!(size)) in container.view(&descriptor).iter() {
        container
            .try_add_later(Asteroid { size: *size })
            .expect("the container stores asteroids");
    }
    assert_eq!(sizes(&container), [1, 1, 4, 4]);

    // Each large asteroid splits in two: it shrinks, and a new one of its type is queued while
    // that type is locked for the bulk update.
    container.bulk_update_later(&descriptor, {
        let container = container.clone();
        move |_index, components!(mut size)| {
            if size.0 > 1 {
                size.0 /= 2;
                container
                    .try_add_later(Asteroid { size: *size })
                    .expect("the container stores asteroids");
            }
        }
    });
    container.apply_pending();

    assert_eq!(sizes(&container), [1, 1, 2, 2, 2, 2]);
}

#[test]
fn a_queued_object_is_added_in_queue_order() {
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));
    let visited = Arc::new(Mutex::new(Vec::new()));
    let record_visits_later = || {
        let visited = Arc::clone(&visited);
        container.bulk_update_later(&descriptor, move |_index, components!(size)| {
            visited.lock().unwrap().push(size.0);
        });
    };

    {
        let _view = container.view(&descriptor);
        record_visits_later();
        container
            .try_add_later(Asteroid { size: Size(5) })
            .expect("the container stores asteroids");
        record_visits_later();
    }

    // Only the second bulk update found the asteroid.
    assert_eq!(*visited.lock().unwrap(), [5]);
}

#[test]
#[should_panic(expected = "`try_add` can't be called while this thread holds a view")]
fn try_add_panics_while_the_thread_holds_a_view() {
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));

    let _view = container.view(&descriptor);
    let _ = container.try_add(Asteroid { size: Size(1) });
}

#[test]
#[should_panic(expected = "`try_add` can't be called while this thread applies queued operations")]
fn try_add_panics_in_a_queued_closure() {
    let container = container();
    container
        .try_add(Asteroid { size: Size(1) })
        .expect("the container stores asteroids");
    let descriptor = container.view_descriptor(component_types!(Size));

    container.bulk_update_later(&descriptor, {
        let container = container.clone();
        move |_index, components!(_size)| {
            let _ = container.try_add(Asteroid { size: Size(2) });
        }
    });
    container.apply_pending();
}

#[test]
fn try_add_waits_for_the_views_of_other_threads() {
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Size));
    let view_is_dropped = AtomicBool::new(false);

    thread::scope(|scope| {
        let (viewing_sender, viewing) = mpsc::channel();

        scope.spawn({
            let (container, descriptor, view_is_dropped) =
                (&container, &descriptor, &view_is_dropped);
            move || {
                let view = container.view(descriptor);
                viewing_sender.send(()).expect("the main thread waits");

                thread::sleep(Duration::from_millis(50));
                view_is_dropped.store(true, Ordering::SeqCst);
                drop(view);
            }
        });
        viewing.recv().expect("the other thread takes its view");

        container
            .try_add(Asteroid { size: Size(1) })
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
                let descriptor = container.view_descriptor(component_types!(Size));
                while !stop.load(Ordering::Relaxed) {
                    let _outer = container.view(&descriptor);
                    for _ in 0..4 {
                        black_box(container.view(&descriptor).len());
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
            for size in 0..100 {
                container
                    .try_add(Asteroid { size: Size(size) })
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
                    (0..100)
                        .map(|n| {
                            container
                                .try_add(Asteroid {
                                    size: Size(thread * 100 + n),
                                })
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
