use std::collections::HashSet;

use nalfecs::{Container, Object, ObjectIndex, TaskGuard, component_types, components};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i32);

// The object types derive nothing: an index needs no trait of its object type.

#[nalfecs::object]
pub struct Enemy {
    position: Position,
    health: Health,
}

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

/// An object type that no container of these tests stores.
#[nalfecs::object]
pub struct Ghost {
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

/// The positions of all objects, sorted.
fn positions(container: &Container) -> Vec<i32> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);

    let mut positions = Vec::new();
    session
        .views()
        .for_each(|_index, components!(position)| positions.push(position.0));
    positions.sort_unstable();

    positions
}

#[test]
fn adding_returns_the_index_with_the_type_of_the_object() {
    let mut guard = TaskGuard::new();
    let container = container();

    let first: ObjectIndex<Enemy> = container
        .add_blocking(&mut guard, enemy(1))
        .expect("the container stores enemies");
    let mut rocks: Vec<ObjectIndex<Rock>> = Vec::new();
    container
        .add_many_blocking(
            &mut guard,
            [2, 3].map(|seed| Rock {
                position: Position(seed),
            }),
            |rock| rocks.push(rock),
        )
        .expect("the container stores rocks");

    // The type is the one that the container knows the object by.
    assert_eq!(
        ObjectIndex::from(first).typed::<Enemy>(&container),
        Some(first)
    );
    assert_eq!(rocks.len(), 2);
    for rock in rocks {
        assert_eq!(
            ObjectIndex::from(rock).typed::<Rock>(&container),
            Some(rock)
        );
    }
}

#[test]
fn an_index_gets_the_type_of_its_object_only() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let rock = add(
        &container,
        Rock {
            position: Position(2),
        },
    );

    assert!(enemy.typed::<Enemy>(&container).is_some());
    assert!(enemy.typed::<Rock>(&container).is_none());
    assert!(rock.typed::<Rock>(&container).is_some());
    assert!(rock.typed::<Enemy>(&container).is_none());
    // The container stores no ghosts.
    assert!(enemy.typed::<Ghost>(&container).is_none());
}

#[test]
fn a_typed_index_converts_back_to_the_index_it_came_from() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let typed: ObjectIndex<Enemy> = enemy.typed(&container).expect("it is an enemy");

    assert_eq!(ObjectIndex::from(typed), enemy);
}

#[test]
fn the_type_of_an_index_says_nothing_about_whether_the_object_exists() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));

    container.remove_later(&guard, enemy);
    container.apply_pending_blocking(&mut guard);
    assert_eq!(positions(&container), []);

    let typed = enemy.typed::<Enemy>(&container).expect("it was an enemy");
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    assert!(session.views().get(typed).is_none());
}

#[test]
fn a_view_and_its_object_types_look_up_a_typed_index() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let rock = add(
        &container,
        Rock {
            position: Position(2),
        },
    );
    let typed_enemy = enemy.typed::<Enemy>(&container).expect("it is an enemy");
    let typed_rock = rock.typed::<Rock>(&container).expect("it is a rock");

    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    assert_eq!(
        view.get(typed_enemy)
            .map(|components!(position)| position.0),
        Some(1)
    );
    assert_eq!(
        view.get(typed_rock).map(|components!(position)| position.0),
        Some(2)
    );
    // An index without a type is still taken.
    assert_eq!(
        view.get(enemy).map(|components!(position)| position.0),
        Some(1)
    );

    let found: Vec<_> = view
        .object_types()
        .map(|object_type| {
            (
                object_type
                    .get(typed_enemy)
                    .map(|components!(position)| position.0),
                object_type
                    .get(typed_rock)
                    .map(|components!(position)| position.0),
            )
        })
        .collect();
    assert_eq!(found, [(Some(1), None), (None, Some(2))]);
}

#[test]
fn an_object_is_removed_by_its_typed_index() {
    let mut guard = TaskGuard::new();
    let container = container();
    let first = add(&container, enemy(1));
    let second = add(&container, enemy(2));
    add(&container, enemy(3));
    let first = first.typed::<Enemy>(&container).expect("it is an enemy");
    let second = second.typed::<Enemy>(&container).expect("it is an enemy");

    container.remove_later(&guard, first);
    {
        let descriptor = container.view_descriptor(component_types!(Position));
        let session = container.enter_blocking(&mut guard, &descriptor);
        session.remove_later(second);
    }
    container.apply_pending_blocking(&mut guard);

    assert_eq!(positions(&container), [3]);
}

#[test]
fn typed_indices_are_compared_and_hashed_like_the_indices_they_came_from() {
    fn assert_traits<T: Copy + Ord + std::hash::Hash + std::fmt::Debug + Send + Sync>() {}
    assert_traits::<ObjectIndex<Enemy>>();
    assert_traits::<ObjectIndex>();

    let container = container();
    let indices = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let typed = indices.map(|index| index.typed::<Enemy>(&container).expect("it is an enemy"));

    assert!(typed[0] != typed[1]);
    assert_eq!(typed[0] < typed[1], indices[0] < indices[1]);
    assert_eq!(typed[2].cmp(&typed[1]), indices[2].cmp(&indices[1]));

    let distinct: HashSet<_> = [typed[0], typed[0], typed[1], typed[2]].into();
    assert_eq!(distinct.len(), 3);
    let distinct: HashSet<ObjectIndex> = [indices[0], typed[0].into(), indices[1]].into();
    assert_eq!(distinct.len(), 2);

    assert_eq!(format!("{:?}", typed[0]), format!("{:?}", indices[0]));
}
