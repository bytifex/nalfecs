use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use nalfecs::{Container, Object, ObjectIndex, TaskGuard, component_types, components};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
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
        health: Health(seed * 10),
    }
}

/// The healths of the objects in `indices` that exist.
fn healths(container: &Container, indices: &[ObjectIndex]) -> Vec<Option<Health>> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    indices
        .iter()
        .map(|index| view.get(*index).map(|components!(health)| *health))
        .collect()
}

#[test]
fn an_update_is_applied_after_the_view() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let descriptor = container.view_descriptor(component_types!(Position, Health));

    container
        .enter_blocking(&mut guard, &descriptor)
        .views()
        .for_each(|_index, components!(position, health)| {
            let amount = position.0;
            health.update_later(move |health| health.0 += amount);

            // The view still shows the value it locked.
            assert_eq!(health.0, position.0 * 10);
        });

    assert_eq!(
        healths(&container, &enemies),
        [Some(Health(11)), Some(Health(22)), Some(Health(33))]
    );
}

#[test]
fn updates_see_the_changes_of_the_updates_before_them() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health, Health));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        let components!(health, same_health) = view.get(enemy).expect("the enemy exists");

        health.update_later(|health| health.0 *= 2);
        same_health.update_later(|health| health.0 += 1);
        health.update_later(|health| health.0 *= 2);
    }

    // ((10 * 2) + 1) * 2
    assert_eq!(healths(&container, &[enemy]), [Some(Health(42))]);
}

#[test]
fn an_update_follows_its_object_when_the_object_moves() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let descriptor = container.view_descriptor(component_types!(Health));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        // Removing the first enemy moves the last one into its place.
        session.remove_later(enemies[0]);

        let components!(health) = view.get(enemies[2]).expect("the enemy exists");
        health.update_later(|health| health.0 += 1);
    }

    assert_eq!(
        healths(&container, &enemies),
        [None, Some(Health(20)), Some(Health(31))]
    );
}

/// Sets `called` when the returned closure runs, and `dropped` when it is dropped.
fn observed_update(
    called: &Arc<AtomicBool>,
    dropped: &Arc<AtomicUsize>,
) -> impl FnOnce(&mut Health) + Send + 'static {
    struct CountsDrop(Arc<AtomicUsize>);

    impl Drop for CountsDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let called = Arc::clone(called);
    let counts_drop = CountsDrop(Arc::clone(dropped));
    move |_health| {
        let _counts_drop = counts_drop;
        called.store(true, Ordering::SeqCst);
    }
}

#[test]
fn an_update_of_an_object_removed_before_it_is_dropped_uncalled() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));
    let called = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicUsize::new(0));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        let components!(health) = view.get(enemy).expect("the enemy exists");

        session.remove_later(enemy);
        health.update_later(observed_update(&called, &dropped));
    }

    assert_eq!(healths(&container, &[enemy]), [None]);
    assert!(!called.load(Ordering::SeqCst));
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

#[test]
fn an_update_queued_before_the_removal_of_its_object_is_called() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));
    let called = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicUsize::new(0));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        let components!(health) = view.get(enemy).expect("the enemy exists");

        health.update_later(observed_update(&called, &dropped));
        session.remove_later(enemy);
    }

    assert_eq!(healths(&container, &[enemy]), [None]);
    assert!(called.load(Ordering::SeqCst));
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

#[test]
fn updates_reach_every_object_type_of_the_view() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let rock = add(
        &container,
        Rock {
            position: Position(5),
        },
    );
    let descriptor = container.view_descriptor(component_types!(Position));

    container
        .enter_blocking(&mut guard, &descriptor)
        .views()
        .for_each(|_index, components!(position)| {
            position.update_later(|position| position.0 = -position.0);
        });

    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let positions =
        [enemy, rock].map(|index| view.get(index).map(|components!(position)| *position));
    assert_eq!(positions, [Some(Position(-1)), Some(Position(-5))]);
}

#[test]
fn updates_queued_by_several_threads_are_all_applied() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies: Vec<ObjectIndex> = (0..100).map(|seed| add(&container, enemy(seed))).collect();
    let descriptor = container.view_descriptor(component_types!(Health));

    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let mut guard = TaskGuard::new();
                container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .for_each(|_index, components!(health)| {
                        health.update_later(|health| health.0 += 1);
                    });
            });
        }
    });
    container.apply_pending_blocking(&mut guard);

    let expected: Vec<_> = (0..100).map(|seed| Some(Health(seed * 10 + 4))).collect();
    assert_eq!(healths(&container, &enemies), expected);
}

#[test]
#[should_panic(expected = "a session can't be entered while this thread applies queued operations")]
fn entering_a_session_in_an_update_panics() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let components!(health) = view.get(enemy).expect("the enemy exists");
    health.update_later({
        let container = container.clone();
        move |_health| {
            let mut guard = TaskGuard::new();
            let _session = container.enter_blocking(&mut guard, ());
        }
    });
    drop(session);

    // Reached only if the update was not applied when the session ended.
    container.apply_pending_blocking(&mut guard);
}
