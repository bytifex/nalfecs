use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};

use nalfecs::{Container, Guard, Object, ObjectIndex, component_types, components};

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
    let mut guard = Guard::new();
    container
        .try_add(&mut guard, object)
        .expect("the container stores this object type")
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

/// The positions of the objects in `indices` that exist, in a new view of `guard`.
fn positions(
    container: &Container,
    guard: &Guard,
    indices: &[ObjectIndex],
) -> Vec<Option<Position>> {
    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(guard, &descriptor);

    indices
        .iter()
        .map(|index| view.get(*index).map(|components!(position)| *position))
        .collect()
}

#[test]
fn a_queued_removal_removes_the_object_when_it_is_applied() {
    let mut guard = Guard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let rock = add(&container, rock(4));

    container.remove_later(&guard, enemies[0]);
    container.remove_later(&guard, rock);
    container.apply_pending(&mut guard);

    assert_eq!(
        positions(
            &container,
            &guard,
            &[enemies[0], enemies[1], enemies[2], rock]
        ),
        [None, Some(Position(2)), Some(Position(3)), None]
    );
}

#[test]
fn removing_an_object_that_is_gone_does_nothing() {
    let mut guard = Guard::new();
    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));

    container.remove_later(&guard, enemies[0]);
    container.remove_later(&guard, enemies[0]);
    container.apply_pending(&mut guard);
    container.remove_later(&guard, enemies[0]);
    container.apply_pending(&mut guard);

    assert_eq!(
        positions(&container, &guard, &enemies),
        [None, Some(Position(2))]
    );
}

#[test]
fn an_index_of_another_container_is_left_out() {
    let mut guard = Guard::new();
    let small_container = Container::builder().with_container_of::<Rock>().build();
    let container = container();
    let enemy = add(&container, enemy(1));
    let rock = add(&container, rock(2));

    // The second object container of `container` doesn't exist in `small_container`.
    small_container.remove_later(&guard, rock);
    small_container.apply_pending(&mut guard);
    container.apply_pending(&mut guard);

    assert_eq!(
        positions(&container, &guard, &[enemy, rock]),
        [Some(Position(1)), Some(Position(2))]
    );
}

#[test]
fn applying_with_nothing_queued_does_nothing() {
    let mut guard = Guard::new();
    let container = container();
    let enemy = add(&container, enemy(1));

    container.apply_pending(&mut guard);

    assert_eq!(positions(&container, &guard, &[enemy]), [Some(Position(1))]);
}

#[test]
fn apply_pending_cannot_be_called_while_a_view_of_the_guard_exists() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/apply_pending_under_a_view.rs");
}

#[test]
#[should_panic(expected = "queued operations can't be applied while a view of the guard exists")]
fn apply_pending_panics_after_a_view_of_the_guard_was_leaked() {
    let mut guard = Guard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    container.remove_later(&guard, enemy);

    // The objects stay locked for reading, so `apply_pending` would wait forever.
    let descriptor = container.view_descriptor(component_types!(Position));
    std::mem::forget(container.view(&guard, &descriptor));
    container.apply_pending(&mut guard);
}

#[test]
fn apply_pending_waits_for_the_views_of_other_threads() {
    let mut guard = Guard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let enemies = container.view_descriptor(component_types!(Color));
    let view_is_dropped = AtomicBool::new(false);

    std::thread::scope(|scope| {
        let (viewing_sender, viewing) = mpsc::channel();

        scope.spawn({
            let (container, enemies, view_is_dropped) = (&container, &enemies, &view_is_dropped);
            move || {
                let guard = Guard::new();
                let view = container.view(&guard, enemies);
                viewing_sender.send(()).expect("the main thread waits");

                std::thread::sleep(std::time::Duration::from_millis(50));
                view_is_dropped.store(true, Ordering::SeqCst);
                drop(view);
            }
        });
        viewing.recv().expect("the other thread takes its view");

        container.remove_later(&guard, enemy);
        container.apply_pending(&mut guard);
        assert!(view_is_dropped.load(Ordering::SeqCst));
    });

    assert_eq!(positions(&container, &guard, &[enemy]), [None]);
}

#[test]
fn removals_queued_by_several_threads_are_all_applied() {
    let mut guard = Guard::new();
    let container = container();
    let enemies: Vec<ObjectIndex> = (0..400).map(|seed| add(&container, enemy(seed))).collect();

    std::thread::scope(|scope| {
        for enemies in enemies.chunks(100) {
            let container = &container;
            scope.spawn(move || {
                let guard = Guard::new();
                // Every second enemy of the chunk.
                for enemy in enemies.iter().step_by(2) {
                    container.remove_later(&guard, *enemy);
                }
            });
        }
    });
    container.apply_pending(&mut guard);

    let remaining = positions(&container, &guard, &enemies);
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
    let mut guard = Guard::new();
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

    container.apply_pending(&mut guard);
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
fn a_view_applies_what_was_queued_before_it() {
    let guard = Guard::new();
    let container = container();
    let enemy = add(&container, enemy(1));

    container.remove_later(&guard, enemy);

    assert_eq!(positions(&container, &guard, &[enemy]), [None]);
}

#[test]
fn what_is_queued_during_a_view_is_applied_when_the_view_ends() {
    let guard = Guard::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let container = counted_container();
    let counted = add(&container, counted(1, &drops));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let view = container.view(&guard, &descriptor);
        container.remove_later(&guard, counted);

        assert!(view.get(counted).is_some());
        assert_eq!(drops.load(Ordering::SeqCst), 0);
    }

    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn nothing_is_applied_when_a_nested_view_ends() {
    let guard = Guard::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let container = counted_container();
    let counted = add(&container, counted(1, &drops));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let _outer = container.view(&guard, &descriptor);
        {
            let _nested = container.view(&guard, &descriptor);
            container.remove_later(&guard, counted);
        }
        // A view taken while another one is held applies nothing either.
        let _ = container.view(&guard, &descriptor);

        assert_eq!(drops.load(Ordering::SeqCst), 0);
    }

    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn what_is_queued_is_handed_over_when_the_last_view_of_the_guard_ends() {
    let guard = Guard::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let container = counted_container();
    let counted = add(&container, counted(1, &drops));
    let descriptor = container.view_descriptor(component_types!(Position));

    let first = container.view(&guard, &descriptor);
    let second = container.view(&guard, &descriptor);
    container.remove_later(&guard, counted);

    // The view that was taken first ends first: the guard still has one.
    drop(first);
    assert_eq!(drops.load(Ordering::SeqCst), 0);

    drop(second);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn the_operations_of_a_guard_keep_their_order_with_and_without_a_view() {
    let mut guard = Guard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position));
    let multiply_later = |factor: i32| {
        container.bulk_update_later(
            &guard,
            &descriptor,
            move |_index, components!(mut position)| {
                position.0 *= factor;
            },
        );
    };

    // Without a view: (1 * 2).
    multiply_later(2);
    {
        // Taking the view applies what is queued. In the view: ((2 + 1) * 10).
        let view = container.view(&guard, &descriptor);
        let components!(position) = view.get(enemy).expect("the enemy exists");
        position.update_later(|position| position.0 += 1);
        multiply_later(10);
    }
    // Without a view again, behind what the view queued: (30 * 3), and then (90 - 5).
    multiply_later(3);
    container.bulk_update_later(&guard, &descriptor, |_index, components!(mut position)| {
        position.0 -= 5;
    });
    container.apply_pending(&mut guard);

    assert_eq!(
        positions(&container, &guard, &[enemy]),
        [Some(Position(85))]
    );
}

#[test]
fn apply_pending_leaves_out_what_was_queued_through_a_guard_with_an_open_view() {
    let mut guard = Guard::new();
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
                let guard = Guard::new();
                let view = container.view(&guard, everything);
                container.remove_later(&guard, enemy);
                queued_sender.send(()).expect("the main thread waits");

                end_view.recv().expect("the main thread says when");
                drop(view);
            }
        });
        queued.recv().expect("the other thread queues the removal");

        // The removal is still in the guard of the other thread, whose view is open. Nothing
        // is queued, so this neither waits nor removes.
        container.apply_pending(&mut guard);
        assert_eq!(container.view(&guard, &enemies).len(), 1);

        end_view_sender.send(()).expect("the other thread waits");
        other.join().expect("the other thread panicked");
    });

    // Handed over when the view ended; applied then or now.
    container.apply_pending(&mut guard);
    assert_eq!(container.view(&guard, &enemies).len(), 0);
}

#[test]
fn what_is_queued_for_another_container_is_handed_over_too() {
    let mut guard = Guard::new();
    let viewed = container();
    add(&viewed, rock(1));
    let other = container();
    let enemy = add(&other, enemy(2));
    let descriptor = viewed.view_descriptor(component_types!(Position));

    {
        let _view = viewed.view(&guard, &descriptor);
        other.remove_later(&guard, enemy);
    }
    // The view was of the first container, so nothing applied the second one's queue.
    other.apply_pending(&mut guard);

    assert_eq!(positions(&other, &guard, &[enemy]), [None]);
}

#[test]
fn what_is_queued_for_a_container_that_is_gone_is_dropped_when_the_last_view_ends() {
    let guard = Guard::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let viewed = container();
    let descriptor = viewed.view_descriptor(component_types!(Position));

    let view = viewed.view(&guard, &descriptor);
    {
        let gone = counted_container();
        gone.try_add_later(&guard, counted(1, &drops))
            .unwrap_or_else(|_| panic!("the container stores this object type"));
    }
    // The object waits in the guard, which has a view.
    assert_eq!(drops.load(Ordering::SeqCst), 0);

    drop(view);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

/// A task that is spawned on a runtime with several threads may go on, after an `await`, on
/// another thread. Its guard and its view go with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_task_queues_keeps_its_order_across_awaits() {
    let container = container();
    let enemy = add(&container, enemy(1));

    let task = tokio::spawn({
        let container = container.clone();
        async move {
            let guard = Guard::new();
            let descriptor = container.view_descriptor(component_types!(Position));
            let view = container.view(&guard, &descriptor);
            let components!(position) = view.get(enemy).expect("the enemy exists");

            // (1 + 1).
            position.update_later(|position| position.0 += 1);
            tokio::task::yield_now().await;
            // (2 * 10).
            container.bulk_update_later(
                &guard,
                &descriptor,
                |_index, components!(mut position)| {
                    position.0 *= 10;
                },
            );
            tokio::task::yield_now().await;
            // (20 + 3).
            position.update_later(|position| position.0 += 3);

            // Nothing is applied while the view exists.
            assert_eq!(*position, Position(1));
        }
    });
    task.await.expect("the task panicked");

    let mut guard = Guard::new();
    container.apply_pending(&mut guard);
    assert_eq!(
        positions(&container, &guard, &[enemy]),
        [Some(Position(23))]
    );
}

/// The components of a view can be used on other threads while the view is open. What such a
/// thread queues goes through the guard of the view.
#[test]
fn what_another_thread_queues_through_a_view_keeps_its_place() {
    let mut guard = Guard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let view = container.view(&guard, &descriptor);
        let components!(position) = view.get(enemy).expect("the enemy exists");

        // (1 + 1).
        position.update_later(|position| position.0 += 1);
        std::thread::scope(|scope| {
            // (2 * 10).
            scope.spawn(|| position.update_later(|position| position.0 *= 10));
        });

        // Neither is applied while the view is open.
        assert_eq!(*position, Position(1));
    }
    container.apply_pending(&mut guard);

    assert_eq!(
        positions(&container, &guard, &[enemy]),
        [Some(Position(20))]
    );
}

#[test]
fn a_view_that_ends_on_another_thread_hands_over_what_was_queued() {
    let guard = Guard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position));

    let view = container.view(&guard, &descriptor);
    container.remove_later(&guard, enemy);
    std::thread::scope(|scope| {
        scope.spawn(move || drop(view));
    });

    // Another guard finds the removal in the queue.
    let mut other_guard = Guard::new();
    container.apply_pending(&mut other_guard);
    assert_eq!(positions(&container, &other_guard, &[enemy]), [None]);
}

#[test]
fn guards_queue_independently() {
    let viewing = Guard::new();
    let queueing = Guard::new();
    let container = container();
    let rock = add(&container, rock(1));
    let enemies = container.view_descriptor(component_types!(Color));

    let _view = container.view(&viewing, &enemies);
    // The other guard has a view, this one has none: the removal goes straight to the queue,
    // and the first view of this guard applies it, since no view holds the rocks.
    container.remove_later(&queueing, rock);

    assert_eq!(positions(&container, &queueing, &[rock]), [None]);
}

#[test]
fn what_is_queued_under_a_leaked_view_is_handed_over_when_the_guard_is_dropped() {
    let container = container();
    let rock = add(&container, rock(1));
    let enemies = container.view_descriptor(component_types!(Color));

    {
        let guard = Guard::new();
        // The enemies stay locked for reading, and the guard keeps what it is given.
        std::mem::forget(container.view(&guard, &enemies));
        container.remove_later(&guard, rock);
    }

    let mut guard = Guard::new();
    container.apply_pending(&mut guard);
    let rocks = container.view_descriptor(component_types!(Position));
    let view = container
        .view_on::<Rock, _>(&guard, &rocks)
        .expect("the container stores rocks");
    assert!(view.get(rock).is_none());
}

#[test]
fn a_view_applies_only_up_to_an_object_type_that_another_thread_reads() {
    let guard = Guard::new();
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
                let guard = Guard::new();
                let _view = container.view(&guard, counted_objects);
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
            positions(&container, &guard, &[rocks[0], counted, rocks[1]]),
            [None, Some(Position(1)), Some(Position(3))]
        );
        assert_eq!(drops.load(Ordering::SeqCst), 0);

        release.send(()).expect("the other thread waits");
    });

    assert_eq!(
        positions(&container, &guard, &[rocks[0], counted, rocks[1]]),
        [None, None, None]
    );
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

pub struct ViewsOnDrop(Container);

impl Drop for ViewsOnDrop {
    fn drop(&mut self) {
        let guard = Guard::new();
        let descriptor = self.0.view_descriptor(component_types!());
        let _view = self.0.view(&guard, &descriptor);
    }
}

#[nalfecs::object]
pub struct Viewing {
    views_on_drop: ViewsOnDrop,
}

#[test]
#[should_panic(expected = "a view can't be taken while this thread applies queued operations")]
fn a_view_in_the_drop_of_a_removed_component_panics() {
    let mut guard = Guard::new();
    let container = Container::builder().with_container_of::<Viewing>().build();
    let viewing = add(
        &container,
        Viewing {
            views_on_drop: ViewsOnDrop(container.clone()),
        },
    );

    container.remove_later(&guard, viewing);
    container.apply_pending(&mut guard);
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
    let mut guard = Guard::new();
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
        container.apply_pending(&mut guard);
    }));
    assert!(applied.is_err());

    container.apply_pending(&mut guard);
    assert_eq!(positions(&container, &guard, &[rock]), [None]);
}

/// A view is counted for its guard and not for a thread, so it can go to another thread with
/// the task that holds it.
#[test]
fn views_and_guards_are_send_and_sync() {
    fn assert_send_and_sync<T: Send + Sync>() {}

    assert_send_and_sync::<nalfecs::View<'static, (Position, ())>>();
    assert_send_and_sync::<Guard>();
}
