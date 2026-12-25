//! Neither `apply_pending` nor views are kept waiting forever by the other.

use std::{
    hint::black_box,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use nalfecs::{Container, ContainerGuard, ObjectIndex, WouldBlock, component_types, components};

/// How long a test waits for something that must happen before it fails.
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Position(i32);

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

fn container_with_rocks(count: i32) -> (Container, Vec<ObjectIndex>) {
    let mut guard = ContainerGuard::new();
    let container = Container::builder().with_container_of::<Rock>().build();
    let rocks = (0..count)
        .map(|seed| {
            container
                .try_add(
                    &mut guard,
                    Rock {
                        position: Position(seed),
                    },
                )
                .expect("the container stores rocks")
        })
        .collect();

    (container, rocks)
}

#[test]
fn apply_pending_gets_in_while_views_overlap() {
    let (container, rocks) = container_with_rocks(100);
    let stop = Arc::new(AtomicBool::new(false));

    // With this many threads, some view of the rocks exists at nearly every moment.
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let (container, stop) = (container.clone(), Arc::clone(&stop));
            thread::spawn(move || {
                let mut guard = ContainerGuard::new();
                let descriptor = container.view_descriptor(component_types!(Position));
                while !stop.load(Ordering::Relaxed) {
                    let session = container.enter(&mut guard);
                    let _first = session.view(&descriptor);
                    for _ in 0..4 {
                        let further = session.view(&descriptor);
                        let sum: i32 = further.sum(|_index, components!(position)| position.0);
                        black_box(sum);
                    }
                }
            })
        })
        .collect();
    thread::sleep(Duration::from_millis(50));

    let (applied_sender, applied) = mpsc::channel();
    let applier = thread::spawn({
        let container = container.clone();
        move || {
            let mut guard = ContainerGuard::new();
            container.remove_later(&guard, rocks[0]);
            container.apply_pending(&mut guard);
            // The test may have given up waiting.
            let _ = applied_sender.send(());
        }
    });

    let applied = applied.recv_timeout(TIMEOUT);
    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        reader.join().expect("a reader panicked");
    }
    applier.join().expect("the applier panicked");

    assert!(
        applied.is_ok(),
        "apply_pending was kept waiting by the views"
    );
}

#[test]
fn views_get_in_while_apply_pending_is_called_in_a_loop() {
    let (container, rocks) = container_with_rocks(100);
    let stop = Arc::new(AtomicBool::new(false));

    let appliers: Vec<_> = (0..4)
        .map(|_| {
            let (container, stop) = (container.clone(), Arc::clone(&stop));
            let rock = rocks[0];
            thread::spawn(move || {
                let mut guard = ContainerGuard::new();
                while !stop.load(Ordering::Relaxed) {
                    // Removing the rock again changes nothing, but locks the rocks for writing.
                    container.remove_later(&guard, rock);
                    container.apply_pending(&mut guard);
                }
            })
        })
        .collect();
    thread::sleep(Duration::from_millis(50));

    let (viewed_sender, viewed) = mpsc::channel();
    let reader = thread::spawn({
        let container = container.clone();
        move || {
            let mut guard = ContainerGuard::new();
            let descriptor = container.view_descriptor(component_types!(Position));
            for _ in 0..1000 {
                black_box(container.enter(&mut guard).view(&descriptor).len());
            }
            // The test may have given up waiting.
            let _ = viewed_sender.send(());
        }
    });

    let viewed = viewed.recv_timeout(TIMEOUT);
    stop.store(true, Ordering::Relaxed);
    for applier in appliers {
        applier.join().expect("an applier panicked");
    }
    reader.join().expect("the reader panicked");

    assert!(
        viewed.is_ok(),
        "the views were kept waiting by apply_pending"
    );
}

#[test]
fn a_waiting_apply_pending_stops_new_sessions_but_not_the_views_of_an_open_one() {
    let mut guard = ContainerGuard::new();
    let (container, rocks) = container_with_rocks(100);

    let (viewing_sender, viewing) = mpsc::channel();
    let (take_further, take_further_receiver) = mpsc::channel::<()>();
    let (further_len_sender, further_len) = mpsc::channel();
    let viewer = thread::spawn({
        let container = container.clone();
        move || {
            let mut guard = ContainerGuard::new();
            let descriptor = container.view_descriptor(component_types!(Position));
            let session = container.enter(&mut guard);
            let _first = session.view(&descriptor);
            viewing_sender.send(()).expect("the test waits");

            take_further_receiver
                .recv_timeout(TIMEOUT)
                .expect("the test asks for the further view");
            let further = session.view(&descriptor);
            further_len_sender
                .send(further.len())
                .expect("the test waits");
        }
    });
    viewing
        .recv_timeout(TIMEOUT)
        .expect("the viewer takes its view");

    // Waits for the viewer's views to end.
    let applier = thread::spawn({
        let container = container.clone();
        move || {
            let mut guard = ContainerGuard::new();
            container.remove_later(&guard, rocks[0]);
            container.apply_pending(&mut guard);
        }
    });

    let descriptor = container.view_descriptor(component_types!(Position));
    let deadline = Instant::now() + TIMEOUT;
    while container.try_enter(&mut guard).is_ok() {
        assert!(
            Instant::now() < deadline,
            "a new session was never stopped by the waiting apply_pending"
        );
        thread::yield_now();
    }
    assert!(matches!(container.try_enter(&mut guard), Err(WouldBlock)));

    // The viewer's session is open, so its next view must not wait for `apply_pending`,
    // which waits for the viewer.
    take_further.send(()).expect("the viewer waits");
    assert_eq!(further_len.recv_timeout(TIMEOUT), Ok(100));

    viewer.join().expect("the viewer panicked");
    applier.join().expect("the applier panicked");
    assert_eq!(container.enter(&mut guard).view(&descriptor).len(), 99);
}
