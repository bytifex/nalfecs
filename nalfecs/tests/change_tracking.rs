use nalfecs::{Change, Container, Guard, Object, ObjectIndex, component_types, components};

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
    let mut guard = Guard::new();
    container
        .try_add(&mut guard, object)
        .expect("the container stores this object type")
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
    let guard = Guard::new();
    let view = container.view(&guard, descriptor);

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
    let mut guard = Guard::new();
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
        .try_add_later(&guard, enemy(3))
        .expect("the container stores enemies");
    container.apply_pending(&mut guard);

    let view = container.view(&guard, &healths);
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
    let guard = Guard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    {
        let view = container.view(&guard, &healths);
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
    let guard = Guard::new();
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

    assert_eq!(
        health_changes(&container, &healths, &enemies),
        [Change::Unchanged, Change::Changed, Change::Changed]
    );
}

#[test]
fn a_component_that_is_not_tracked_says_so() {
    let guard = Guard::new();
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
    let view = container.view(&guard, &positions);
    let components!(position) = view.get(enemy).expect("the enemy exists");
    assert_eq!(position.change(), Change::Untracked);
}

#[test]
fn possibly_changed_filters_the_objects_to_handle() {
    let guard = Guard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let dog = add(&container, Dog { health: Health(4) });
    let descriptor = container.view_descriptor(component_types!(Health));
    container.view(&guard, &descriptor);

    container.bulk_update_later(&guard, &descriptor, |_index, components!(mut health)| {
        if health.0 == 2 {
            health.0 = 20;
        }
    });

    let view = container.view(&guard, &descriptor);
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
    let mut guard = Guard::new();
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
    container.apply_pending(&mut guard);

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
    let guard = Guard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    {
        let view = container.view(&guard, &healths);
        let components!(health) = view.get(enemies[2]).expect("the enemy exists");
        health.update_later(|health| health.0 += 1);
        // Removing the first enemy moves the last one into its place.
        container.remove_later(&guard, enemies[0]);
    }

    assert_eq!(
        health_changes(&container, &healths, &enemies[1..]),
        [Change::Unchanged, Change::Changed]
    );
}

#[test]
fn a_view_on_one_object_type_leaves_the_changes_of_the_others_unseen() {
    let guard = Guard::new();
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
        let view = container
            .view_on::<Enemy, _>(&guard, &healths)
            .expect("the container stores enemies");
        let components!(health) = view.get(enemy).expect("the enemy exists");
        assert_eq!(health.change(), Change::Changed);
    }

    assert_eq!(
        health_changes(&container, &healths, &[enemy, wolf]),
        [Change::Unchanged, Change::Changed]
    );
}
