//! Neither `apply_pending_blocking` nor sessions are kept waiting forever by the other, and
//! sessions that read the same object types in different orders don't wait for each other.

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

use nalfecs::{
    Container, ObjectIndex, TaskGuard, WouldBlock, component_types, components, view_descriptors,
    views,
};

/// How long a test waits for something that must happen before it fails.
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Position(i32);

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

fn container_with_rocks(count: i32) -> (Container, Vec<ObjectIndex<Rock>>) {
    let mut guard = TaskGuard::new();
    let container = Container::builder().with_container_of::<Rock>().build();
    let rocks = (0..count)
        .map(|seed| {
            container
                .add_blocking(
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
fn apply_pending_blocking_gets_in_while_sessions_overlap() {
    let (container, rocks) = container_with_rocks(100);
    let stop = Arc::new(AtomicBool::new(false));

    // With this many threads, some session that reads the rocks exists at nearly every moment.
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let (container, stop) = (container.clone(), Arc::clone(&stop));
            thread::spawn(move || {
                let mut guard = TaskGuard::new();
                let descriptor = container.view_descriptor(component_types!(Position));
                while !stop.load(Ordering::Relaxed) {
                    let session = container.enter_blocking(&mut guard, &descriptor);
                    let view = session.views();
                    for _ in 0..4 {
                        let sum: i32 = view.sum(|_index, components!(position)| position.0);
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
            let mut guard = TaskGuard::new();
            container.remove_later(&guard, rocks[0]);
            container.apply_pending_blocking(&mut guard);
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
        "apply_pending_blocking was kept waiting by the sessions"
    );
}

#[test]
fn sessions_get_in_while_apply_pending_blocking_is_called_in_a_loop() {
    let (container, rocks) = container_with_rocks(100);
    let stop = Arc::new(AtomicBool::new(false));

    let appliers: Vec<_> = (0..4)
        .map(|_| {
            let (container, stop) = (container.clone(), Arc::clone(&stop));
            let rock = rocks[0];
            thread::spawn(move || {
                let mut guard = TaskGuard::new();
                while !stop.load(Ordering::Relaxed) {
                    // Removing the rock again changes nothing, but locks the rocks for writing.
                    container.remove_later(&guard, rock);
                    container.apply_pending_blocking(&mut guard);
                }
            })
        })
        .collect();
    thread::sleep(Duration::from_millis(50));

    let (entered_sender, entered) = mpsc::channel();
    let reader = thread::spawn({
        let container = container.clone();
        move || {
            let mut guard = TaskGuard::new();
            let descriptor = container.view_descriptor(component_types!(Position));
            for _ in 0..1000 {
                black_box(
                    container
                        .enter_blocking(&mut guard, &descriptor)
                        .views()
                        .len(),
                );
            }
            // The test may have given up waiting.
            let _ = entered_sender.send(());
        }
    });

    let entered = entered.recv_timeout(TIMEOUT);
    stop.store(true, Ordering::Relaxed);
    for applier in appliers {
        applier.join().expect("an applier panicked");
    }
    reader.join().expect("the reader panicked");

    assert!(
        entered.is_ok(),
        "the sessions were kept waiting by apply_pending_blocking"
    );
}

#[test]
fn a_waiting_apply_pending_blocking_stops_new_sessions() {
    let mut guard = TaskGuard::new();
    let (container, rocks) = container_with_rocks(100);

    let (viewing_sender, viewing) = mpsc::channel();
    let (end_session, end_session_receiver) = mpsc::channel::<()>();
    let viewer = thread::spawn({
        let container = container.clone();
        move || {
            let mut guard = TaskGuard::new();
            let descriptor = container.view_descriptor(component_types!(Position));
            let session = container.enter_blocking(&mut guard, &descriptor);
            viewing_sender.send(()).expect("the test waits");

            end_session_receiver
                .recv_timeout(TIMEOUT)
                .expect("the test ends the session");
            drop(session);
        }
    });
    viewing
        .recv_timeout(TIMEOUT)
        .expect("the viewer enters its session");

    // Waits for the viewer's session to end.
    let applier = thread::spawn({
        let container = container.clone();
        move || {
            let mut guard = TaskGuard::new();
            container.remove_later(&guard, rocks[0]);
            container.apply_pending_blocking(&mut guard);
        }
    });

    let descriptor = container.view_descriptor(component_types!(Position));
    let deadline = Instant::now() + TIMEOUT;
    while container.try_enter(&mut guard, &descriptor).is_ok() {
        assert!(
            Instant::now() < deadline,
            "a new session was never stopped by the waiting apply_pending_blocking"
        );
        thread::yield_now();
    }
    assert!(matches!(
        container.try_enter(&mut guard, &descriptor),
        Err(WouldBlock)
    ));

    end_session.send(()).expect("the viewer waits");
    viewer.join().expect("the viewer panicked");
    applier.join().expect("the applier panicked");
    assert_eq!(
        container
            .enter_blocking(&mut guard, &descriptor)
            .views()
            .len(),
        99
    );
}

pub struct Size;

#[nalfecs::object]
pub struct Tree {
    position: Position,
    size: Size,
}

#[nalfecs::object]
pub struct Cloud {
    size: Size,
}

#[test]
fn sessions_that_list_object_types_in_different_orders_finish_while_writers_run() {
    const ROUNDS: usize = 2_000;

    let container = Container::builder()
        .with_container_of::<Rock>()
        .with_container_of::<Tree>()
        .with_container_of::<Cloud>()
        .build();
    let mut guard = TaskGuard::new();
    for seed in 0..10 {
        let (position, size) = (Position(seed), Size);
        container
            .add_blocking(&mut guard, Rock { position })
            .expect("the container stores rocks");
        container
            .add_blocking(&mut guard, Cloud { size })
            .expect("the container stores clouds");
    }

    let (done_sender, done) = mpsc::channel();
    let mut threads = Vec::new();

    // Positions cover the rocks and the trees, sizes cover the trees and the clouds. The
    // readers name them in both orders, and each kind of list twice.
    for reader in 0..4 {
        let (container, done_sender) = (container.clone(), done_sender.clone());
        threads.push(thread::spawn(move || {
            let mut guard = TaskGuard::new();
            let positions = container.view_descriptor(component_types!(Position));
            let sizes = container.view_descriptor(component_types!(Size));
            for _ in 0..ROUNDS {
                let sum = if reader % 2 == 0 {
                    let session =
                        container.enter_blocking(&mut guard, view_descriptors!(&positions, &sizes));
                    let views!(positions, sizes) = session.views();
                    positions.len() + sizes.len()
                } else {
                    let session =
                        container.enter_blocking(&mut guard, view_descriptors!(&sizes, &positions));
                    let views!(sizes, positions) = session.views();
                    positions.len() + sizes.len()
                };
                black_box(sum);
            }
            // The test may have given up waiting.
            let _ = done_sender.send(());
        }));
    }

    // Each writer adds an object of one object type, which waits for that type's readers, and
    // applies what the others queued.
    for writer in 0..3 {
        let (container, done_sender) = (container.clone(), done_sender.clone());
        threads.push(thread::spawn(move || {
            let mut guard = TaskGuard::new();
            for seed in 0..ROUNDS as i32 {
                let (position, size) = (Position(seed), Size);
                let added = match writer {
                    0 => container
                        .add_blocking(&mut guard, Rock { position })
                        .is_ok(),
                    1 => container
                        .add_blocking(&mut guard, Tree { position, size })
                        .is_ok(),
                    _ => container.add_blocking(&mut guard, Cloud { size }).is_ok(),
                };
                assert!(added, "the container stores the object type");
                container.apply_pending_blocking(&mut guard);
            }
            // The test may have given up waiting.
            let _ = done_sender.send(());
        }));
    }

    let thread_count = threads.len();
    for _ in 0..thread_count {
        assert!(
            done.recv_timeout(TIMEOUT).is_ok(),
            "a reader or a writer was kept waiting"
        );
    }
    for thread in threads {
        thread.join().expect("a reader or a writer panicked");
    }

    // Nothing was lost: 10 rocks and 10 clouds at the start, and one object per round of each
    // writer.
    let positions = container.view_descriptor(component_types!(Position));
    let sizes = container.view_descriptor(component_types!(Size));
    let session = container.enter_blocking(&mut guard, view_descriptors!(&positions, &sizes));
    let views!(positions, sizes) = session.views();
    assert_eq!(positions.len(), 10 + 2 * ROUNDS);
    assert_eq!(sizes.len(), 10 + 2 * ROUNDS);
}
