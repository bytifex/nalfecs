use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};

use nalfecs::{
    Container, Object, ObjectContainer, ObjectContainerFor, ObjectIndex, component_types,
    components,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(u8);

#[nalfecs::object(container_name = "EnemyContainer")]
pub struct Enemy {
    position: Position,
    color: Color,
}

#[nalfecs::object(container_name = "RockContainer")]
pub struct Rock {
    position: Position,
}

fn container() -> Container {
    Container::new([
        Box::new(EnemyContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(RockContainer::new()),
    ])
}

fn add<T>(container: &Container, object: T) -> ObjectIndex
where
    T: Object + 'static,
    T::Container: ObjectContainerFor<T>,
{
    container
        .add(object)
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

/// The positions of the objects in `indices` that exist.
fn positions(container: &Container, indices: &[ObjectIndex]) -> Vec<Option<Position>> {
    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(&descriptor);

    indices
        .iter()
        .map(|index| view.get(*index).map(|components!(position)| *position))
        .collect()
}

#[test]
fn a_queued_removal_removes_the_object_when_it_is_applied() {
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let rock = add(&container, rock(4));

    container.remove_later(enemies[0]);
    container.remove_later(rock);
    container.apply_pending();

    assert_eq!(
        positions(&container, &[enemies[0], enemies[1], enemies[2], rock]),
        [None, Some(Position(2)), Some(Position(3)), None]
    );
}

#[test]
fn removing_an_object_that_is_gone_does_nothing() {
    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));

    container.remove_later(enemies[0]);
    container.remove_later(enemies[0]);
    container.apply_pending();
    container.remove_later(enemies[0]);
    container.apply_pending();

    assert_eq!(positions(&container, &enemies), [None, Some(Position(2))]);
}

#[test]
fn an_index_of_another_container_is_left_out() {
    let small_container =
        Container::new([Box::new(RockContainer::new()) as Box<dyn ObjectContainer>]);
    let container = container();
    let enemy = add(&container, enemy(1));
    let rock = add(&container, rock(2));

    // The second object container of `container` doesn't exist in `small_container`.
    small_container.remove_later(rock);
    small_container.apply_pending();
    container.apply_pending();

    assert_eq!(
        positions(&container, &[enemy, rock]),
        [Some(Position(1)), Some(Position(2))]
    );
}

#[test]
fn applying_with_nothing_queued_does_nothing() {
    let container = container();
    let enemy = add(&container, enemy(1));

    container.apply_pending();

    assert_eq!(positions(&container, &[enemy]), [Some(Position(1))]);
}

#[test]
#[should_panic(expected = "queued operations can't be applied while this thread holds a view")]
fn apply_pending_panics_while_the_thread_holds_a_view() {
    let container = container();
    let enemy = add(&container, enemy(1));
    container.remove_later(enemy);

    let descriptor = container.view_descriptor(component_types!(Position));
    let _view = container.view(&descriptor);
    container.apply_pending();
}

#[test]
fn apply_pending_waits_for_the_views_of_other_threads() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let enemies = container.view_descriptor(component_types!(Color));
    let view_is_dropped = AtomicBool::new(false);

    std::thread::scope(|scope| {
        let (viewing_sender, viewing) = mpsc::channel();

        scope.spawn({
            let (container, enemies, view_is_dropped) = (&container, &enemies, &view_is_dropped);
            move || {
                let view = container.view(enemies);
                viewing_sender.send(()).expect("the main thread waits");

                std::thread::sleep(std::time::Duration::from_millis(50));
                view_is_dropped.store(true, Ordering::SeqCst);
                drop(view);
            }
        });
        viewing.recv().expect("the other thread takes its view");

        container.remove_later(enemy);
        container.apply_pending();
        assert!(view_is_dropped.load(Ordering::SeqCst));
    });

    assert_eq!(positions(&container, &[enemy]), [None]);
}

#[test]
fn removals_queued_by_several_threads_are_all_applied() {
    let container = container();
    let enemies: Vec<ObjectIndex> = (0..400).map(|seed| add(&container, enemy(seed))).collect();

    std::thread::scope(|scope| {
        for enemies in enemies.chunks(100) {
            let container = &container;
            scope.spawn(move || {
                // Every second enemy of the chunk.
                for enemy in enemies.iter().step_by(2) {
                    container.remove_later(*enemy);
                }
            });
        }
    });
    container.apply_pending();

    let remaining = positions(&container, &enemies);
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

#[nalfecs::object(container_name = "CountedContainer")]
pub struct Counted {
    position: Position,
    counts_drops: CountsDrops,
}

#[test]
fn the_components_of_a_removed_object_are_dropped_once() {
    let drops = Arc::new(AtomicUsize::new(0));
    let container = Container::new([Box::new(CountedContainer::new()) as Box<dyn ObjectContainer>]);
    let counted = [1, 2].map(|seed| {
        add(
            &container,
            Counted {
                position: Position(seed),
                counts_drops: CountsDrops(Arc::clone(&drops)),
            },
        )
    });

    container.remove_later(counted[0]);
    assert_eq!(drops.load(Ordering::SeqCst), 0);

    container.apply_pending();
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
    Container::new([
        Box::new(CountedContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(RockContainer::new()),
    ])
}

#[test]
fn a_view_applies_what_was_queued_before_it() {
    let container = container();
    let enemy = add(&container, enemy(1));

    container.remove_later(enemy);

    assert_eq!(positions(&container, &[enemy]), [None]);
}

#[test]
fn what_is_queued_during_a_view_is_applied_when_the_view_ends() {
    let drops = Arc::new(AtomicUsize::new(0));
    let container = counted_container();
    let counted = add(&container, counted(1, &drops));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let view = container.view(&descriptor);
        container.remove_later(counted);

        assert!(view.get(counted).is_some());
        assert_eq!(drops.load(Ordering::SeqCst), 0);
    }

    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn nothing_is_applied_when_a_nested_view_ends() {
    let drops = Arc::new(AtomicUsize::new(0));
    let container = counted_container();
    let counted = add(&container, counted(1, &drops));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let _outer = container.view(&descriptor);
        {
            let _nested = container.view(&descriptor);
            container.remove_later(counted);
        }
        // A view taken while another one is held applies nothing either.
        let _ = container.view(&descriptor);

        assert_eq!(drops.load(Ordering::SeqCst), 0);
    }

    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn a_view_applies_only_up_to_an_object_type_that_another_thread_reads() {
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
                let _view = container.view(counted_objects);
                viewing_sender.send(()).expect("the main thread waits");
                release_receiver.recv().expect("the main thread releases");
            }
        });
        viewing.recv().expect("the other thread takes its view");

        container.remove_later(rocks[0]);
        container.remove_later(counted);
        container.remove_later(rocks[1]);

        // The second rock's removal is queued behind the counted object's, which has to wait.
        assert_eq!(
            positions(&container, &[rocks[0], counted, rocks[1]]),
            [None, Some(Position(1)), Some(Position(3))]
        );
        assert_eq!(drops.load(Ordering::SeqCst), 0);

        release.send(()).expect("the other thread waits");
    });

    assert_eq!(
        positions(&container, &[rocks[0], counted, rocks[1]]),
        [None, None, None]
    );
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

pub struct ViewsOnDrop(Container);

impl Drop for ViewsOnDrop {
    fn drop(&mut self) {
        let descriptor = self.0.view_descriptor(component_types!());
        let _view = self.0.view(&descriptor);
    }
}

#[nalfecs::object(container_name = "ViewingContainer")]
pub struct Viewing {
    views_on_drop: ViewsOnDrop,
}

#[test]
#[should_panic(expected = "a view can't be taken while this thread applies queued operations")]
fn a_view_in_the_drop_of_a_removed_component_panics() {
    let container = Container::new([Box::new(ViewingContainer::new()) as Box<dyn ObjectContainer>]);
    let viewing = add(
        &container,
        Viewing {
            views_on_drop: ViewsOnDrop(container.clone()),
        },
    );

    container.remove_later(viewing);
    container.apply_pending();
}

pub struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("dropped");
    }
}

#[nalfecs::object(container_name = "PanickingContainer")]
pub struct Panicking {
    panics_on_drop: PanicsOnDrop,
}

#[test]
fn the_operations_behind_one_that_panics_are_applied_by_the_next_call() {
    let container = Container::new([
        Box::new(PanickingContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(RockContainer::new()),
    ]);
    let panicking = add(
        &container,
        Panicking {
            panics_on_drop: PanicsOnDrop,
        },
    );
    let rock = add(&container, rock(1));

    container.remove_later(panicking);
    container.remove_later(rock);
    let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        container.apply_pending();
    }));
    assert!(applied.is_err());

    container.apply_pending();
    assert_eq!(positions(&container, &[rock]), [None]);
}

/// A view is counted for the thread that took it, so it must not move to another thread.
#[test]
fn views_are_not_send() {
    // If `View` were `Send`, both impls would apply to it, and the call below would not compile.
    trait AmbiguousIfSend<Marker> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}

    <nalfecs::View<'static, (Position, ())> as AmbiguousIfSend<_>>::check();
}
