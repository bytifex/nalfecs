use nalfecs::{Change, Container, Object, ObjectIndex, TaskGuard, component_types, components};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i32);

#[nalfecs::object]
pub struct Enemy {
    position: Position,
    #[tracked]
    health: Health,
}

/// A dog's health is not tracked.
#[nalfecs::object]
pub struct Dog {
    health: Health,
}

fn container() -> Container {
    Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Dog>()
        .build()
}

fn add<T: Object>(container: &Container, object: T) -> ObjectIndex {
    let mut guard = TaskGuard::new();
    container
        .add_blocking(&mut guard, object)
        .expect("the container stores this object type")
        .into()
}

fn enemy(health: i32) -> Enemy {
    Enemy {
        position: Position(0),
        health: Health(health),
    }
}

/// What a new view of `descriptor` says about the health of each object in `indices`.
fn health_changes<L>(
    container: &Container,
    descriptor: &nalfecs::ViewDescriptor<L>,
    indices: &[ObjectIndex],
) -> Vec<Change>
where
    L: nalfecs::ComponentList,
    for<'v> L::Refs<'v>: HealthFirst<'v>,
{
    let mut guard = TaskGuard::new();
    let session = container.enter_blocking(&mut guard, descriptor);
    let view = session.views();

    indices
        .iter()
        .map(|index| {
            view.get(*index)
                .expect("the object exists")
                .health()
                .change()
        })
        .collect()
}

/// The components of a list that starts with a health.
trait HealthFirst<'v> {
    fn health(&self) -> nalfecs::ComponentRef<'v, Health>;
}

impl<'v, Tail> HealthFirst<'v> for (nalfecs::ComponentRef<'v, Health>, Tail) {
    fn health(&self) -> nalfecs::ComponentRef<'v, Health> {
        self.0
    }
}

#[test]
fn possibly_changed_is_false_only_for_unchanged() {
    assert!(Change::Changed.possibly_changed());
    assert!(Change::Untracked.possibly_changed());
    assert!(!Change::Unchanged.possibly_changed());
}

#[test]
fn a_new_object_counts_as_changed_once() {
    let mut guard = TaskGuard::new();
    let container = container();
    let healths = container.view_descriptor(component_types!(Health));
    let first = add(&container, enemy(1));

    assert_eq!(
        health_changes(&container, &healths, &[first]),
        [Change::Changed]
    );
    assert_eq!(
        health_changes(&container, &healths, &[first]),
        [Change::Unchanged]
    );

    let second = add(&container, enemy(2));
    container
        .add_later(&guard, enemy(3))
        .expect("the container stores enemies");
    container.apply_pending_blocking(&mut guard);

    let session = container.enter_blocking(&mut guard, &healths);
    let view = session.views();
    let mut changes = Vec::new();
    view.for_each(|index, components!(health)| {
        changes.push((index == first, index == second, health.change()));
    });
    assert_eq!(
        changes,
        [
            (true, false, Change::Unchanged),
            (false, true, Change::Changed),
            (false, false, Change::Changed),
        ]
    );
}

#[test]
fn an_update_marks_only_its_component_as_changed() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    {
        let session = container.enter_blocking(&mut guard, &healths);
        let view = session.views();
        let components!(health) = view.get(enemies[1]).expect("the enemy exists");
        health.update_later(|health| health.0 += 1);

        // Nothing changed before this view was taken.
        assert_eq!(health.change(), Change::Unchanged);
    }

    assert_eq!(
        health_changes(&container, &healths, &enemies),
        [Change::Unchanged, Change::Changed, Change::Unchanged]
    );
    assert_eq!(
        health_changes(&container, &healths, &enemies),
        [Change::Unchanged; 3]
    );
}

#[test]
fn a_bulk_update_marks_what_it_writes_and_not_what_it_reads() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 20, 300].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    container.bulk_update_later(&guard, &healths, |_index, components!(mut health)| {
        match health.0 {
            // Read only.
            1 => {}
            20 => health.set(Health(21)),
            // Written through the accessor.
            _ => health.0 += 1,
        }
    });
    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        health_changes(&container, &healths, &enemies),
        [Change::Unchanged, Change::Changed, Change::Changed]
    );
}

#[test]
fn a_split_bulk_update_marks_what_it_writes_and_not_what_it_reads() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 20, 300, 4000].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    container.bulk_update_split_blocking(&mut guard, &healths, |enemies| {
        for chunk in enemies.chunks(2) {
            chunk.for_each(|_index, components!(mut health)| {
                match health.0 {
                    // Read only.
                    1 | 4000 => {}
                    20 => health.set(Health(21)),
                    // Written through the accessor.
                    _ => health.0 += 1,
                }
            });
        }
    });

    assert_eq!(
        health_changes(&container, &healths, &enemies),
        [
            Change::Unchanged,
            Change::Changed,
            Change::Changed,
            Change::Unchanged
        ]
    );
}

#[test]
fn a_component_that_is_not_tracked_says_so() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, Dog { health: Health(2) });
    let descriptor = container.view_descriptor(component_types!(Health));

    assert_eq!(
        health_changes(&container, &descriptor, &[enemy, dog]),
        [Change::Changed, Change::Untracked]
    );
    assert_eq!(
        health_changes(&container, &descriptor, &[enemy, dog]),
        [Change::Unchanged, Change::Untracked]
    );

    // A position is tracked in no object type.
    let positions = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &positions);
    let view = session.views();
    let components!(position) = view.get(enemy).expect("the enemy exists");
    assert_eq!(position.change(), Change::Untracked);
}

#[test]
fn possibly_changed_filters_the_objects_to_handle() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let dog = add(&container, Dog { health: Health(4) });
    let descriptor = container.view_descriptor(component_types!(Health));
    container.enter_blocking(&mut guard, &descriptor).views();

    container.bulk_update_later(&guard, &descriptor, |_index, components!(mut health)| {
        if health.0 == 2 {
            health.0 = 20;
        }
    });

    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let mut to_handle = Vec::new();
    view.for_each(|index, components!(health)| {
        if health.change().possibly_changed() {
            to_handle.push(index);
        }
    });

    // The enemy that changed, and the dog, whose health is not tracked.
    assert_eq!(to_handle, [enemies[1], dog]);
}

#[test]
fn each_descriptor_remembers_its_own_last_view() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let first = container.view_descriptor(component_types!(Health));
    let second = container.view_descriptor(component_types!(Health));

    assert_eq!(
        health_changes(&container, &first, &[enemy]),
        [Change::Changed]
    );
    assert_eq!(
        health_changes(&container, &first, &[enemy]),
        [Change::Unchanged]
    );

    // A clone starts with what the original has seen, and goes its own way from there.
    let clone_of_first = first.clone();
    assert_eq!(
        health_changes(&container, &second, &[enemy]),
        [Change::Changed]
    );

    container.bulk_update_later(&guard, &first, |_index, components!(mut health)| {
        health.0 += 1
    });
    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        health_changes(&container, &first, &[enemy]),
        [Change::Changed]
    );
    assert_eq!(
        health_changes(&container, &first, &[enemy]),
        [Change::Unchanged]
    );
    assert_eq!(
        health_changes(&container, &clone_of_first, &[enemy]),
        [Change::Changed]
    );
    assert_eq!(
        health_changes(&container, &second, &[enemy]),
        [Change::Changed]
    );
}

#[test]
fn the_record_of_a_change_follows_its_object() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    {
        let session = container.enter_blocking(&mut guard, &healths);
        let view = session.views();
        let components!(health) = view.get(enemies[2]).expect("the enemy exists");
        health.update_later(|health| health.0 += 1);
        // Removing the first enemy moves the last one into its place.
        session.remove_later(enemies[0]);
    }

    assert_eq!(
        health_changes(&container, &healths, &enemies[1..]),
        [Change::Unchanged, Change::Changed]
    );
}

/// What a new view of `descriptor` says about each object in `indices`: whether it was
/// added, and whether its health changed.
fn additions<L>(
    container: &Container,
    descriptor: &nalfecs::ViewDescriptor<L>,
    indices: &[ObjectIndex],
) -> Vec<(Option<bool>, Change)>
where
    L: nalfecs::ComponentList,
    for<'v> L::Refs<'v>: HealthFirst<'v>,
{
    let mut guard = TaskGuard::new();
    let session = container.enter_blocking(&mut guard, descriptor);
    let view = session.views();

    indices
        .iter()
        .map(|index| {
            let health = view.get(*index).expect("the object exists").health();

            (health.is_added(), health.change())
        })
        .collect()
}

#[test]
fn a_new_object_is_added_until_the_next_view() {
    let mut guard = TaskGuard::new();
    let container = container();
    let healths = container.view_descriptor(component_types!(Health));
    let first = add(&container, enemy(1));

    assert_eq!(
        additions(&container, &healths, &[first]),
        [(Some(true), Change::Changed)]
    );
    assert_eq!(
        additions(&container, &healths, &[first]),
        [(Some(false), Change::Unchanged)]
    );

    // An object that is queued is added when the queue is applied.
    container
        .add_later(&guard, enemy(2))
        .expect("the container stores enemies");
    container.apply_pending_blocking(&mut guard);

    let session = container.enter_blocking(&mut guard, &healths);
    let mut added = Vec::new();
    session.views().for_each(|index, components!(health)| {
        added.push((index == first, health.is_added()));
    });
    assert_eq!(added, [(true, Some(false)), (false, Some(true))]);
}

#[test]
fn an_object_that_changed_is_not_added() {
    let mut guard = TaskGuard::new();
    let container = container();
    let healths = container.view_descriptor(component_types!(Health));
    let enemy = add(&container, enemy(1));
    additions(&container, &healths, &[enemy]);

    {
        let session = container.enter_blocking(&mut guard, &healths);
        let view = session.views();
        let components!(health) = view.get(enemy).expect("the enemy exists");
        health.update_later(|health| health.0 += 1);
    }

    assert_eq!(
        additions(&container, &healths, &[enemy]),
        [(Some(false), Change::Changed)]
    );
}

#[test]
fn a_component_that_is_not_tracked_knows_whether_its_object_was_added() {
    let mut guard = TaskGuard::new();
    let container = container();
    let positions = container.view_descriptor(component_types!(Position));
    let enemy = add(&container, enemy(1));

    for expected in [Some(true), Some(false)] {
        let session = container.enter_blocking(&mut guard, &positions);
        let view = session.views();
        let components!(position) = view.get(enemy).expect("the enemy exists");

        assert_eq!(position.change(), Change::Untracked);
        assert_eq!(position.is_added(), expected);
    }
}

#[test]
fn an_object_type_without_a_tracked_component_does_not_record_additions() {
    let container = container();
    let healths = container.view_descriptor(component_types!(Health));
    let dog = add(&container, Dog { health: Health(1) });

    assert_eq!(
        additions(&container, &healths, &[dog]),
        [(None, Change::Untracked)]
    );
}

#[test]
fn each_descriptor_sees_an_addition_once() {
    let container = container();
    let healths = container.view_descriptor(component_types!(Health));
    let other_healths = container.view_descriptor(component_types!(Health));
    let enemy = add(&container, enemy(1));

    assert_eq!(additions(&container, &healths, &[enemy])[0].0, Some(true));
    assert_eq!(additions(&container, &healths, &[enemy])[0].0, Some(false));
    assert_eq!(
        additions(&container, &other_healths, &[enemy])[0].0,
        Some(true)
    );
}

#[test]
fn the_record_of_an_addition_follows_its_object() {
    let mut guard = TaskGuard::new();
    let container = container();
    let healths = container.view_descriptor(component_types!(Health));
    let old = [1, 2].map(|health| add(&container, enemy(health)));
    additions(&container, &healths, &old);
    let new = add(&container, enemy(3));

    // Removing the first enemy moves the last one, the new one, into its place.
    container.remove_later(&guard, old[0]);
    container.apply_pending_blocking(&mut guard);

    assert_eq!(
        additions(&container, &healths, &[old[1], new]),
        [
            (Some(false), Change::Unchanged),
            (Some(true), Change::Changed)
        ]
    );
}

#[test]
fn a_view_on_one_object_type_leaves_the_changes_of_the_others_unseen() {
    let mut guard = TaskGuard::new();
    #[nalfecs::object]
    pub struct Wolf {
        #[tracked]
        health: Health,
    }

    let container = Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Wolf>()
        .build();
    let enemy = add(&container, enemy(1));
    let wolf = add(&container, Wolf { health: Health(2) });
    let healths = container.view_descriptor(component_types!(Health));

    {
        let healths = healths.on::<Enemy>().expect("the container stores enemies");
        let session = container.enter_blocking(&mut guard, healths);
        let view = session.views();
        let components!(health) = view.get(enemy).expect("the enemy exists");
        assert_eq!(health.change(), Change::Changed);
    }

    assert_eq!(
        health_changes(&container, &healths, &[enemy, wolf]),
        [Change::Unchanged, Change::Changed]
    );
}

#[test]
fn a_list_of_one_descriptor_is_a_visit_of_the_descriptor() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));
    let health_change = |guard: &mut TaskGuard| {
        let session = container.enter_blocking(guard, nalfecs::view_descriptors!(&descriptor));
        let nalfecs::views!(view) = session.views();
        let components!(health) = view.get(enemy).expect("the enemy is in the view");

        health.change()
    };

    assert_eq!(health_change(&mut guard), Change::Changed);
    assert_eq!(health_change(&mut guard), Change::Unchanged);
    assert_eq!(
        health_changes(&container, &descriptor, &[enemy]),
        [Change::Unchanged]
    );
}

#[test]
fn a_session_that_could_not_be_entered_is_not_a_visit() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    add(
        &container,
        Dog {
            health: Health(100),
        },
    );
    let healths = container.view_descriptor(component_types!(Health));

    std::thread::scope(|scope| {
        let (writing_sender, writing) = std::sync::mpsc::channel();
        let (release, release_receiver) = std::sync::mpsc::channel::<()>();

        // A bulk update holds the dogs for writing for as long as its closure runs at the
        // dog. By then it has released the enemies, which come first, and has written
        // nothing.
        scope.spawn({
            let container = &container;
            let healths = container.view_descriptor(component_types!(Health));
            move || {
                let mut guard = TaskGuard::new();
                container.bulk_update_later(
                    &guard,
                    &healths,
                    move |_index, components!(health)| {
                        if health.0 == 100 {
                            writing_sender.send(()).expect("the main thread waits");
                            release_receiver.recv().expect("the main thread releases");
                        }
                    },
                );
                container.apply_pending_blocking(&mut guard);
            }
        });
        writing
            .recv()
            .expect("the other thread applies its bulk update");

        // It gets the enemies and fails at the dogs.
        assert!(container.try_enter(&mut guard, &healths).is_err());

        release.send(()).expect("the other thread waits");
    });

    // No view has shown the enemy's health yet.
    assert_eq!(
        health_changes(&container, &healths, &[enemy]),
        [Change::Changed]
    );
}
