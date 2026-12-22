use nalfecs::{
    Change, Container, Object, ObjectIndex, OptionalComponent, component_types, components,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i32);

#[nalfecs::object(container_name = "EnemyContainer")]
pub struct Enemy {
    position: Position,
    #[tracked]
    health: Health,
}

/// A dog's health is not tracked.
#[nalfecs::object(container_name = "DogContainer")]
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
    container
        .try_add(object)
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
    let view = container.view(descriptor);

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
        .try_add_later(enemy(3))
        .expect("the container stores enemies");
    container.apply_pending();

    let view = container.view(&healths);
    let changes: Vec<_> = view
        .iter()
        .map(|(index, components!(health))| (index == first, index == second, health.change()))
        .collect();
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
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    {
        let view = container.view(&healths);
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
    let container = container();
    let enemies = [1, 20, 300].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    container.bulk_update_later(&healths, |_index, components!(mut health)| {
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
    let view = container.view(&positions);
    let components!(position) = view.get(enemy).expect("the enemy exists");
    assert_eq!(position.change(), Change::Untracked);
}

#[test]
fn possibly_changed_filters_the_objects_to_handle() {
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let dog = add(&container, Dog { health: Health(4) });
    let descriptor = container.view_descriptor(component_types!(Health));
    container.view(&descriptor);

    container.bulk_update_later(&descriptor, |_index, components!(mut health)| {
        if health.0 == 2 {
            health.0 = 20;
        }
    });

    let view = container.view(&descriptor);
    let to_handle: Vec<ObjectIndex> = view
        .iter()
        .filter(|(_index, components!(health))| health.change().possibly_changed())
        .map(|(index, _components)| index)
        .collect();

    // The enemy that changed, and the dog, whose health is not tracked.
    assert_eq!(to_handle, [enemies[1], dog]);
}

#[test]
fn each_descriptor_remembers_its_own_last_view() {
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

    container.bulk_update_later(&first, |_index, components!(mut health)| health.0 += 1);
    container.apply_pending();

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
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let healths = container.view_descriptor(component_types!(Health));
    health_changes(&container, &healths, &enemies);

    {
        let view = container.view(&healths);
        let components!(health) = view.get(enemies[2]).expect("the enemy exists");
        health.update_later(|health| health.0 += 1);
        // Removing the first enemy moves the last one into its place.
        container.remove_later(enemies[0]);
    }

    assert_eq!(
        health_changes(&container, &healths, &enemies[1..]),
        [Change::Unchanged, Change::Changed]
    );
}

#[test]
fn a_view_on_one_object_type_leaves_the_changes_of_the_others_unseen() {
    #[nalfecs::object(container_name = "WolfContainer")]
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
        let view = container.view_on::<Enemy, _>(&healths);
        let components!(health) = view.get(enemy).expect("the enemy exists");
        assert_eq!(health.change(), Change::Changed);
    }

    assert_eq!(
        health_changes(&container, &healths, &[enemy, wolf]),
        [Change::Unchanged, Change::Changed]
    );
}

#[test]
fn optional_components_report_their_changes() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, Dog { health: Health(2) });
    let descriptor = container.view_descriptor(component_types!(Option<Position>, Health));
    let optional_healths = container.view_descriptor(component_types!(Option<Health>));

    let view = container.view(&optional_healths);
    let change_of = |index: ObjectIndex| {
        let components!(health) = view.get(index).expect("the object exists");
        match health {
            OptionalComponent::Present(health) => Some(health.change()),
            OptionalComponent::Optional(health) => Some(health.change()),
            OptionalComponent::Absent => None,
        }
    };
    assert_eq!(change_of(enemy), Some(Change::Changed));
    assert_eq!(change_of(dog), Some(Change::Untracked));

    // The dog has no position.
    let view = container.view(&descriptor);
    let components!(position, _health) = view.get(dog).expect("the dog exists");
    assert!(matches!(position, OptionalComponent::Absent));
}
