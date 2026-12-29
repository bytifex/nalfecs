use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};

use nalfecs::{Container, Object, ObjectIndex, TaskGuard, component_types, components};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(u8);

#[nalfecs::object]
pub struct Enemy {
    position: Position,
    color: Color,
}

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

fn container() -> Container {
    Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Rock>()
        .build()
}

fn add<T: Object>(container: &Container, object: T) -> ObjectIndex {
    let mut guard = TaskGuard::new();
    container
        .add_blocking(&mut guard, object)
        .expect("the container stores this object type")
        .into()
}

fn enemy(seed: i32) -> Enemy {
    Enemy {
        position: Position(seed),
        color: Color(seed as u8),
    }
}

fn rock(seed: i32) -> Rock {
    Rock {
        position: Position(seed),
    }
}

/// The positions of the objects in `indices` that exist, in a new session of `guard`.
fn positions(
    container: &Container,
    guard: &mut TaskGuard,
    indices: &[ObjectIndex],
) -> Vec<Option<Position>> {
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(guard, &descriptor);
    let view = session.views();

    indices
        .iter()
        .map(|index| view.get(*index).map(|components!(position)| *position))
        .collect()
}

#[test]
fn a_queued_removal_removes_the_object_when_it_is_applied() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let rock = add(&container, rock(4));

    container.remove_later(&guard, enemies[0]);
    container.remove_later(&guard, rock);
    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        positions(
            &container,
            &mut guard,
            &[enemies[0], enemies[1], enemies[2], rock]
        ),
        [None, Some(Position(2)), Some(Position(3)), None]
    );
}

#[test]
fn removing_an_object_that_is_gone_does_nothing() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));

    container.remove_later(&guard, enemies[0]);
    container.remove_later(&guard, enemies[0]);
    container.apply_pending_blocking(&mut guard);
    container.remove_later(&guard, enemies[0]);
    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        positions(&container, &mut guard, &enemies),
        [None, Some(Position(2))]
    );
}

#[test]
fn an_index_of_another_container_is_left_out() {
    let mut guard = TaskGuard::new();
    let small_container = Container::builder().with_container_of::<Rock>().build();
    let container = container();
    let enemy = add(&container, enemy(1));
    let rock = add(&container, rock(2));

    // The second object container of `container` doesn't exist in `small_container`.
    small_container.remove_later(&guard, rock);
    small_container.apply_pending_blocking(&mut guard);
    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        positions(&container, &mut guard, &[enemy, rock]),
        [Some(Position(1)), Some(Position(2))]
    );
}

#[test]
fn applying_with_nothing_queued_does_nothing() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));

    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        positions(&container, &mut guard, &[enemy]),
        [Some(Position(1))]
    );
}

#[test]
fn apply_pending_blocking_cannot_be_called_during_a_session_of_the_guard() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/apply_pending_blocking_during_a_session.rs");
}

#[test]
fn the_guard_cannot_queue_during_its_session() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/remove_later_during_a_session.rs");
}

#[test]
fn apply_pending_blocking_waits_for_the_sessions_of_other_threads() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let enemies = container.view_descriptor(component_types!(Color));
    let view_is_dropped = AtomicBool::new(false);

    std::thread::scope(|scope| {
        let (viewing_sender, viewing) = mpsc::channel();

        scope.spawn({
            let (container, enemies, view_is_dropped) = (&container, &enemies, &view_is_dropped);
            move || {
                let mut guard = TaskGuard::new();
                let session = container.enter_blocking(&mut guard, enemies);
                let _view = session.views();
                viewing_sender.send(()).expect("the main thread waits");

                std::thread::sleep(std::time::Duration::from_millis(50));
                view_is_dropped.store(true, Ordering::SeqCst);
                drop(session);
            }
        });
        viewing.recv().expect("the other thread takes its view");

        container.remove_later(&guard, enemy);
        container.apply_pending_blocking(&mut guard);
        assert!(view_is_dropped.load(Ordering::SeqCst));
    });

    assert_eq!(positions(&container, &mut guard, &[enemy]), [None]);
}

#[test]
fn removals_queued_by_several_threads_are_all_applied() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies: Vec<ObjectIndex> = (0..400).map(|seed| add(&container, enemy(seed))).collect();

    std::thread::scope(|scope| {
        for enemies in enemies.chunks(100) {
            let container = &container;
            scope.spawn(move || {
                let guard = TaskGuard::new();
                // Every second enemy of the chunk.
                for enemy in enemies.iter().step_by(2) {
                    container.remove_later(&guard, *enemy);
                }
            });
        }
    });
    container.apply_pending_blocking(&mut guard);

    let remaining = positions(&container, &mut guard, &enemies);
    for (seed, position) in remaining.into_iter().enumerate() {
        let expected = (seed % 2 == 1).then_some(Position(seed as i32));
        assert_eq!(position, expected);
    }
}

pub struct CountsDrops(Arc<AtomicUsize>);

impl Drop for CountsDrops {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[nalfecs::object]
pub struct Counted {
    position: Position,
    counts_drops: CountsDrops,
}

#[test]
fn the_components_of_a_removed_object_are_dropped_once() {
    let mut guard = TaskGuard::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let container = Container::builder().with_container_of::<Counted>().build();
    let counted = [1, 2].map(|seed| {
        add(
            &container,
            Counted {
                position: Position(seed),
                counts_drops: CountsDrops(Arc::clone(&drops)),
            },
        )
    });

    container.remove_later(&guard, counted[0]);
    assert_eq!(drops.load(Ordering::SeqCst), 0);

    container.apply_pending_blocking(&mut guard);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    drop(container);
    assert_eq!(drops.load(Ordering::SeqCst), 2);
}

fn counted(seed: i32, drops: &Arc<AtomicUsize>) -> Counted {
    Counted {
        position: Position(seed),
        counts_drops: CountsDrops(Arc::clone(drops)),
    }
}

fn counted_container() -> Container {
    Container::builder()
        .with_container_of::<Counted>()
        .with_container_of::<Rock>()
        .build()
}

#[test]
fn entering_a_session_applies_what_was_queued_before_it() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));

    container.remove_later(&guard, enemy);

    assert_eq!(positions(&container, &mut guard, &[enemy]), [None]);
}

#[test]
fn what_is_queued_in_a_session_is_applied_when_the_session_ends() {
    let mut guard = TaskGuard::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let container = counted_container();
    let counted = add(&container, counted(1, &drops));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        session.remove_later(counted);

        assert!(view.get(counted).is_some());
        assert_eq!(drops.load(Ordering::SeqCst), 0);
    }

    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn nothing_is_applied_when_a_view_ends() {
    let mut guard = TaskGuard::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let container = counted_container();
    let counted = add(&container, counted(1, &drops));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        {
            let _view = session.views();
            session.remove_later(counted);
        }
        // No view is left, but the session goes on and keeps its locks.
        assert_eq!(drops.load(Ordering::SeqCst), 0);
    }

    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn the_operations_of_a_guard_keep_their_order_in_and_out_of_a_session() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position));

    // Outside a session: (1 * 2).
    container.bulk_update_later(&guard, &descriptor, |_index, components!(mut position)| {
        position.0 *= 2;
    });
    {
        // Entering the session applies what is queued. In the session: ((2 + 1) * 10).
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        let components!(position) = view.get(enemy).expect("the enemy exists");
        position.update_later(|position| position.0 += 1);
        session.bulk_update_later(&descriptor, |_index, components!(mut position)| {
            position.0 *= 10;
        });
    }
    // Outside again, behind what the session queued: (30 * 3), and then (90 - 5).
    container.bulk_update_later(&guard, &descriptor, |_index, components!(mut position)| {
        position.0 *= 3;
    });
    container.bulk_update_later(&guard, &descriptor, |_index, components!(mut position)| {
        position.0 -= 5;
    });
    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        positions(&container, &mut guard, &[enemy]),
        [Some(Position(85))]
    );
}

#[test]
fn apply_pending_blocking_leaves_out_what_was_queued_in_an_open_session_of_another_guard() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let everything = container.view_descriptor(component_types!(Position));
    let enemies = container.view_descriptor(component_types!(Color));

    std::thread::scope(|scope| {
        let (queued_sender, queued) = mpsc::channel();
        let (end_view_sender, end_view) = mpsc::channel::<()>();

        let other = scope.spawn({
            let (container, everything) = (&container, &everything);
            move || {
                let mut guard = TaskGuard::new();
                let session = container.enter_blocking(&mut guard, everything);
                let _view = session.views();
                session.remove_later(enemy);
                queued_sender.send(()).expect("the main thread waits");

                end_view.recv().expect("the main thread says when");
                drop(session);
            }
        });
        queued.recv().expect("the other thread queues the removal");

        // The removal is still in the guard of the other thread, whose session is open.
        // Nothing is queued, so this neither waits nor removes.
        container.apply_pending_blocking(&mut guard);
        assert_eq!(
            container.enter_blocking(&mut guard, &enemies).views().len(),
            1
        );

        end_view_sender.send(()).expect("the other thread waits");
        other.join().expect("the other thread panicked");
    });

    // Handed over when the session ended; applied then or now.
    container.apply_pending_blocking(&mut guard);
    assert_eq!(
        container.enter_blocking(&mut guard, &enemies).views().len(),
        0
    );
}

/// A task that is spawned on a runtime with several threads may go on, after an `await`, on
/// another thread. Its guard, its session and its view go with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_task_queues_keeps_its_order_across_awaits() {
    let container = container();
    let enemy = add(&container, enemy(1));

    let task = tokio::spawn({
        let container = container.clone();
        async move {
            let mut guard = TaskGuard::new();
            let descriptor = container.view_descriptor(component_types!(Position));
            let session = container.enter_blocking(&mut guard, &descriptor);
            let view = session.views();
            let components!(position) = view.get(enemy).expect("the enemy exists");

            // (1 + 1).
            position.update_later(|position| position.0 += 1);
            tokio::task::yield_now().await;
            // (2 * 10).
            session.bulk_update_later(&descriptor, |_index, components!(mut position)| {
                position.0 *= 10;
            });
            tokio::task::yield_now().await;
            // (20 + 3).
            position.update_later(|position| position.0 += 3);

            // Nothing is applied during the session.
            assert_eq!(*position, Position(1));
        }
    });
    task.await.expect("the task panicked");

    let mut guard = TaskGuard::new();
    container.apply_pending_blocking(&mut guard);
    assert_eq!(
        positions(&container, &mut guard, &[enemy]),
        [Some(Position(23))]
    );
}

/// The components of a view can be used on other threads while the view is open. What such a
/// thread queues goes through the guard of the view's session.
#[test]
fn what_another_thread_queues_through_a_view_keeps_its_place() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        let components!(position) = view.get(enemy).expect("the enemy exists");

        // (1 + 1).
        position.update_later(|position| position.0 += 1);
        std::thread::scope(|scope| {
            // (2 * 10).
            scope.spawn(|| position.update_later(|position| position.0 *= 10));
        });

        // Neither is applied during the session.
        assert_eq!(*position, Position(1));
    }
    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        positions(&container, &mut guard, &[enemy]),
        [Some(Position(20))]
    );
}

#[test]
fn a_session_can_be_shared_with_other_threads() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        std::thread::scope(|scope| {
            for enemy in &enemies[..2] {
                let session = &session;
                scope.spawn(move || {
                    let view = session.views();
                    assert!(view.get(*enemy).is_some());
                    session.remove_later(*enemy);
                });
            }
        });
    }

    assert_eq!(
        positions(&container, &mut guard, &enemies),
        [None, None, Some(Position(3))]
    );
}

#[test]
fn a_session_that_ends_on_another_thread_hands_over_what_was_queued() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));

    let session = container.enter_blocking(&mut guard, ());
    session.remove_later(enemy);
    std::thread::scope(|scope| {
        scope.spawn(move || drop(session));
    });

    // Another guard finds the removal in the queue.
    let mut other_guard = TaskGuard::new();
    container.apply_pending_blocking(&mut other_guard);
    assert_eq!(positions(&container, &mut other_guard, &[enemy]), [None]);
}

#[test]
fn guards_queue_independently() {
    let mut viewing = TaskGuard::new();
    let mut queueing = TaskGuard::new();
    let container = container();
    let rock = add(&container, rock(1));
    let enemies = container.view_descriptor(component_types!(Color));

    let session = container.enter_blocking(&mut viewing, &enemies);
    let _view = session.views();
    // The other guard has a session, this one has none: the removal waits in this guard,
    // and entering a session of it hands the removal over and applies it, since no view
    // holds the rocks.
    container.remove_later(&queueing, rock);

    assert_eq!(positions(&container, &mut queueing, &[rock]), [None]);
}

#[test]
fn what_a_session_queued_goes_behind_what_reached_the_queue_before_its_end() {
    let mut viewing = TaskGuard::new();
    let mut queueing = TaskGuard::new();
    let container = container();
    let rock = add(&container, rock(1));
    let all_positions = container.view_descriptor(component_types!(Position));

    {
        let session = container.enter_blocking(&mut viewing, &all_positions);
        // Queued first, but it stays with the guard until the session ends.
        session.bulk_update_later(&all_positions, |_index, components!(mut position)| {
            position.0 *= 3
        });
        // It reaches the queue when its guard hands it over, and waits there for the
        // session to end.
        container.bulk_update_later(
            &queueing,
            &all_positions,
            |_index, components!(mut position)| position.0 += 10,
        );
        queueing.hand_over();
    }

    container.apply_pending_blocking(&mut viewing);
    assert_eq!(
        positions(&container, &mut viewing, &[rock]),
        [Some(Position((1 + 10) * 3))]
    );
}

#[test]
fn what_a_guard_queued_is_applied_by_others_once_it_is_handed_over() {
    let mut queueing = TaskGuard::new();
    let mut applying = TaskGuard::new();
    let container = container();
    let rocks = [1, 2].map(|seed| add(&container, rock(seed)));

    container.remove_later(&queueing, rocks[0]);
    // The removal is still with its guard.
    container.apply_pending_blocking(&mut applying);
    assert_eq!(
        positions(&container, &mut applying, &rocks),
        [Some(Position(1)), Some(Position(2))]
    );

    queueing.hand_over();
    container.remove_later(&queueing, rocks[1]);
    container.apply_pending_blocking(&mut applying);
    // The first removal reached the queue, the second one waits in the guard again.
    assert_eq!(
        positions(&container, &mut applying, &rocks),
        [None, Some(Position(2))]
    );
}

#[test]
fn a_guard_that_is_dropped_hands_over_what_it_queued() {
    let mut applying = TaskGuard::new();
    let container = container();
    let rock = add(&container, rock(1));

    {
        let queueing = TaskGuard::new();
        container.remove_later(&queueing, rock);
    }

    container.apply_pending_blocking(&mut applying);
    assert_eq!(positions(&container, &mut applying, &[rock]), [None]);
}

#[test]
fn apply_pending_blocking_applies_what_its_guard_queued() {
    let mut guard = TaskGuard::new();
    let mut other = TaskGuard::new();
    let container = container();
    let rock = add(&container, rock(1));

    container.remove_later(&guard, rock);
    container.apply_pending_blocking(&mut guard);

    assert_eq!(positions(&container, &mut other, &[rock]), [None]);
}

#[test]
fn what_a_guard_queued_goes_behind_what_reached_the_queue_before_it_is_handed_over() {
    let all_positions =
        |container: &Container| container.view_descriptor(component_types!(Position));
    // The other guard's update reaches the queue first; this guard's comes behind it, when
    // `apply_pending_blocking` is called through this guard and when a session of it starts.
    for hands_over_by_applying in [true, false] {
        let mut guard = TaskGuard::new();
        let mut other = TaskGuard::new();
        let container = container();
        let rock = add(&container, rock(1));
        let descriptor = all_positions(&container);

        container.bulk_update_later(&guard, &descriptor, |_index, components!(mut position)| {
            position.0 *= 3
        });
        container.bulk_update_later(&other, &descriptor, |_index, components!(mut position)| {
            position.0 += 10
        });
        other.hand_over();

        if hands_over_by_applying {
            container.apply_pending_blocking(&mut guard);
        }
        assert_eq!(
            positions(&container, &mut guard, &[rock]),
            [Some(Position((1 + 10) * 3))]
        );
    }
}

#[test]
fn what_a_session_queued_waits_for_a_session_that_reads_its_object_type() {
    let mut queueing = TaskGuard::new();
    let mut viewing = TaskGuard::new();
    let container = container();
    let rock = add(&container, rock(1));
    let all_positions = container.view_descriptor(component_types!(Position));

    let reading = container.enter_blocking(&mut viewing, &all_positions);
    {
        let session = container.enter_blocking(&mut queueing, ());
        session.remove_later(rock);
    }
    // The removal could not be applied when its session ended: the rocks are being read.
    assert!(reading.views().get(rock).is_some());

    // The end of the session that read them applies it.
    drop(reading);
    assert_eq!(positions(&container, &mut queueing, &[rock]), [None]);
}

#[test]
fn what_is_queued_in_a_leaked_session_is_handed_over_when_the_guard_is_dropped() {
    let container = container();
    let rock = add(&container, rock(1));

    {
        let mut guard = TaskGuard::new();
        let session = container.enter_blocking(&mut guard, ());
        session.remove_later(rock);
        // The session never ends, so the guard keeps the removal.
        std::mem::forget(session);
    }

    let mut guard = TaskGuard::new();
    container.apply_pending_blocking(&mut guard);
    assert_eq!(positions(&container, &mut guard, &[rock]), [None]);
}

#[test]
fn a_leaked_session_keeps_what_it_read_locked_for_reading() {
    let container = container();
    let rock = add(&container, rock(1));
    let all_positions = container.view_descriptor(component_types!(Position));

    let mut leaking = TaskGuard::new();
    std::mem::forget(container.enter_blocking(&mut leaking, &all_positions));

    // Other sessions still read the rocks. The removal needs them for writing, which it
    // never gets: it stays queued.
    let mut guard = TaskGuard::new();
    container.remove_later(&guard, rock);
    assert!(positions(&container, &mut guard, &[rock])[0].is_some());
    assert!(positions(&container, &mut guard, &[rock])[0].is_some());
}

#[test]
fn entering_a_session_applies_only_up_to_an_object_type_that_another_thread_reads() {
    let mut guard = TaskGuard::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let container = counted_container();
    let counted = add(&container, counted(1, &drops));
    let rocks = [2, 3].map(|seed| add(&container, rock(seed)));
    let counted_objects = container.view_descriptor(component_types!(CountsDrops));

    std::thread::scope(|scope| {
        let (viewing_sender, viewing) = mpsc::channel();
        let (release, release_receiver) = mpsc::channel::<()>();

        scope.spawn({
            let (container, counted_objects) = (&container, &counted_objects);
            move || {
                let mut guard = TaskGuard::new();
                let session = container.enter_blocking(&mut guard, counted_objects);
                let _view = session.views();
                viewing_sender.send(()).expect("the main thread waits");
                release_receiver.recv().expect("the main thread releases");
            }
        });
        viewing.recv().expect("the other thread takes its view");

        container.remove_later(&guard, rocks[0]);
        container.remove_later(&guard, counted);
        container.remove_later(&guard, rocks[1]);

        // The second rock's removal is queued behind the counted object's, which has to wait.
        assert_eq!(
            positions(&container, &mut guard, &[rocks[0], counted, rocks[1]]),
            [None, Some(Position(1)), Some(Position(3))]
        );
        assert_eq!(drops.load(Ordering::SeqCst), 0);

        release.send(()).expect("the other thread waits");
    });

    assert_eq!(
        positions(&container, &mut guard, &[rocks[0], counted, rocks[1]]),
        [None, None, None]
    );
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

pub struct EntersOnDrop(Container);

impl Drop for EntersOnDrop {
    fn drop(&mut self) {
        let mut guard = TaskGuard::new();
        let _session = self.0.enter_blocking(&mut guard, ());
    }
}

#[nalfecs::object]
pub struct Entering {
    enters_on_drop: EntersOnDrop,
}

#[test]
#[should_panic(expected = "a session can't be entered while this thread applies queued operations")]
fn entering_a_session_in_the_drop_of_a_removed_component_panics() {
    let mut guard = TaskGuard::new();
    let container = Container::builder().with_container_of::<Entering>().build();
    let entering = add(
        &container,
        Entering {
            enters_on_drop: EntersOnDrop(container.clone()),
        },
    );

    container.remove_later(&guard, entering);
    container.apply_pending_blocking(&mut guard);
}

pub struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("dropped");
    }
}

#[nalfecs::object]
pub struct Panicking {
    panics_on_drop: PanicsOnDrop,
}

#[test]
fn the_operations_behind_one_that_panics_are_applied_by_the_next_call() {
    let mut guard = TaskGuard::new();
    let container = Container::builder()
        .with_container_of::<Panicking>()
        .with_container_of::<Rock>()
        .build();
    let panicking = add(
        &container,
        Panicking {
            panics_on_drop: PanicsOnDrop,
        },
    );
    let rock = add(&container, rock(1));

    container.remove_later(&guard, panicking);
    container.remove_later(&guard, rock);
    let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        container.apply_pending_blocking(&mut guard);
    }));
    assert!(applied.is_err());

    container.apply_pending_blocking(&mut guard);
    assert_eq!(positions(&container, &mut guard, &[rock]), [None]);
}

/// None of them belongs to a thread, so they can go to another thread with the task that holds
/// them.
#[test]
fn the_operations_queued_after_one_whose_drop_panics_are_applied() {
    struct PanicsOnDrop;

    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("the operation panics when it is dropped");
        }
    }

    let mut guard = TaskGuard::new();
    let container = container();
    let rocks = [1, 2].map(|seed| add(&container, rock(seed)));
    let all_positions = container.view_descriptor(component_types!(Position));

    let owned = PanicsOnDrop;
    container.bulk_update_later(
        &guard,
        &all_positions,
        move |_index, components!(mut position)| {
            let _owned = &owned;
            position.0 += 10;
        },
    );
    let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        container.apply_pending_blocking(&mut guard);
    }));

    // The update was applied before it was dropped.
    assert!(applied.is_err());
    assert_eq!(
        positions(&container, &mut guard, &rocks),
        [Some(Position(11)), Some(Position(12))]
    );

    container.remove_later(&guard, rocks[0]);
    container.apply_pending_blocking(&mut guard);
    assert_eq!(
        positions(&container, &mut guard, &rocks),
        [None, Some(Position(12))]
    );
}

#[test]
fn views_sessions_and_guards_are_send_and_sync() {
    fn assert_send_and_sync<T: Send + Sync>() {}

    assert_send_and_sync::<nalfecs::View<'static, (Position, ())>>();
    assert_send_and_sync::<
        nalfecs::Session<'static, &'static nalfecs::ViewDescriptor<(Position, ())>>,
    >();
    assert_send_and_sync::<TaskGuard>();
}
