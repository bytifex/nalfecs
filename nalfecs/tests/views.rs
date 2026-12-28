use nalfecs::{
    Container, Object, ObjectIndex, TaskGuard, WouldBlock, component_types, components,
    view_descriptors, views,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(u8);

#[nalfecs::object]
pub struct Enemy {
    position: Position,
    health: Health,
    color: Color,
}

// The same components as an enemy's first two, in another field order.
#[nalfecs::object]
pub struct Dog {
    health: Health,
    position: Position,
}

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

fn container() -> Container {
    Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Dog>()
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
        color: Color(seed as u8),
    }
}

fn dog(seed: i32) -> Dog {
    Dog {
        health: Health(seed * 10),
        position: Position(seed),
    }
}

fn rock(seed: i32) -> Rock {
    Rock {
        position: Position(seed),
    }
}

#[test]
fn view_covers_the_object_types_with_every_component() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    add(&container, rock(3));

    let descriptor = container.view_descriptor(component_types!(Position, Health));

    let mut objects = Vec::new();
    container
        .enter_blocking(&mut guard, &descriptor)
        .views()
        .for_each(|index, components!(position, health)| {
            objects.push((index, *position, *health));
        });

    assert_eq!(
        objects,
        [
            (enemy, Position(1), Health(10)),
            (dog, Position(2), Health(20)),
        ]
    );
}

#[test]
fn components_come_in_the_order_of_the_list() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    add(&container, dog(2));

    let descriptor = container.view_descriptor(component_types!(Health, Color, Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut objects = Vec::new();
    view.for_each(|_index, components!(health, color, position)| {
        objects.push((*health, *color, *position));
    });

    assert_eq!(objects, [(Health(10), Color(1), Position(1))]);
}

#[test]
fn a_component_type_can_be_listed_twice() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, dog(2));

    let descriptor = container.view_descriptor(component_types!(Position, Health, Position));

    let mut objects = Vec::new();
    container
        .enter_blocking(&mut guard, &descriptor)
        .views()
        .for_each(|_index, components!(first, health, second)| {
            objects.push((*first, *health, *second));
        });

    assert_eq!(objects, [(Position(2), Health(20), Position(2))]);
}

#[test]
fn the_empty_list_covers_every_object() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    let rock = add(&container, rock(3));

    let descriptor = container.view_descriptor(component_types!());
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut indices = Vec::new();
    view.for_each(|index, components!()| indices.push(index));
    assert_eq!(indices, [enemy, dog, rock]);
    assert_eq!(view.len(), 3);
    assert!(!view.is_empty());
}

#[test]
fn view_without_objects_is_empty() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, rock(3));

    let descriptor = container.view_descriptor(component_types!(Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    assert_eq!(view.len(), 0);
    assert!(view.is_empty());
    assert!(!view.any(|_index, components!(_health)| true));
}

/// A container with five enemies (seeds 0 to 4) and five dogs (seeds 100 to 104). A view
/// yields the enemies first.
fn enemies_and_dogs() -> Container {
    let container = container();
    for seed in 0..5 {
        add(&container, enemy(seed));
        add(&container, dog(seed + 100));
    }

    container
}

#[test]
fn for_each_visits_the_objects_of_every_object_type() {
    let mut guard = TaskGuard::new();
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut nested = Vec::new();
    for object_type in view.object_types() {
        for (index, components!(position, health)) in object_type.iter() {
            nested.push((index, *position, *health));
        }
    }

    let mut visited = Vec::new();
    view.for_each(|index, components!(position, health)| {
        visited.push((index, *position, *health));
    });

    assert_eq!(visited.len(), 10);
    assert_eq!(visited, nested);
}

#[test]
fn components_from_for_each_can_be_kept_as_long_as_the_view() {
    let mut guard = TaskGuard::new();
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut kept = Vec::new();
    view.for_each(|_index, components!(position)| kept.push(position));
    let positions: Vec<i32> = kept.iter().map(|position| position.0).collect();

    assert_eq!(positions, [0, 1, 2, 3, 4, 100, 101, 102, 103, 104]);
}

#[test]
fn fold_hands_on_what_the_closure_returned() {
    let mut guard = TaskGuard::new();
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let positions = view.fold(
        Vec::new(),
        |mut positions, _index, components!(position)| {
            positions.push(position.0);
            positions
        },
    );

    assert_eq!(positions, [0, 1, 2, 3, 4, 100, 101, 102, 103, 104]);
}

#[test]
fn sum_adds_up_a_value_of_each_object() {
    let mut guard = TaskGuard::new();
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let healths: i32 = view.sum(|_index, components!(_position, health)| health.0);
    let positions: i64 = view.sum(|_index, components!(position, _health)| i64::from(position.0));

    assert_eq!(healths, 100 + 5100);
    assert_eq!(positions, 10 + 510);
}

#[test]
fn count_counts_the_objects_that_match() {
    let mut guard = TaskGuard::new();
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    assert_eq!(
        view.count(|_index, components!(position)| position.0 >= 3),
        7
    );
    assert_eq!(
        view.count(|_index, components!(_position)| true),
        view.len()
    );
    assert_eq!(view.count(|_index, components!(_position)| false), 0);
}

#[test]
fn find_returns_the_first_match_and_visits_nothing_after_it() {
    let mut guard = TaskGuard::new();
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut visited = 0;
    let found = view.find(|_index, components!(position, _health)| {
        visited += 1;
        position.0 >= 2
    });
    let (index, components!(position, health)) = found.expect("an enemy matches");
    let components!(position_by_index, _health) = view.get(index).expect("the object is alive");

    assert_eq!((*position, *health), (Position(2), Health(20)));
    assert_eq!(*position_by_index, Position(2));
    assert_eq!(visited, 3);

    let mut visited = 0;
    let found = view.find(|_index, components!(position, _health)| {
        visited += 1;
        position.0 < 0
    });

    assert!(found.is_none());
    assert_eq!(visited, 10);
}

#[test]
fn any_and_all_stop_at_the_object_that_decides() {
    let mut guard = TaskGuard::new();
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut visited = 0;
    assert!(view.any(|_index, components!(position)| {
        visited += 1;
        position.0 == 1
    }));
    assert_eq!(visited, 2);

    let mut visited = 0;
    assert!(!view.any(|_index, components!(position)| {
        visited += 1;
        position.0 < 0
    }));
    assert_eq!(visited, 10);

    // The first dog is the sixth object.
    let mut visited = 0;
    assert!(!view.all(|_index, components!(position)| {
        visited += 1;
        position.0 < 100
    }));
    assert_eq!(visited, 6);

    let mut visited = 0;
    assert!(view.all(|_index, components!(position)| {
        visited += 1;
        position.0 >= 0
    }));
    assert_eq!(visited, 10);
}

#[test]
fn the_methods_of_a_view_without_objects() {
    let mut guard = TaskGuard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut visited = 0;
    view.for_each(|_index, components!(_position, _health)| visited += 1);
    let sum: i32 = view.sum(|_index, components!(_position, health)| health.0);

    assert_eq!(visited, 0);
    assert_eq!(
        view.fold(7, |_last, _index, components!(_position, _health)| 0),
        7
    );
    assert_eq!(sum, 0);
    assert_eq!(
        view.count(|_index, components!(_position, _health)| true),
        0
    );
    assert!(
        view.find(|_index, components!(_position, _health)| true)
            .is_none()
    );
    assert!(!view.any(|_index, components!(_position, _health)| true));
    assert!(view.all(|_index, components!(_position, _health)| false));
}

#[test]
fn object_types_yield_their_own_objects() {
    let mut guard = TaskGuard::new();
    let container = container();
    let first_enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    let second_enemy = add(&container, enemy(3));
    add(&container, rock(4));

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut object_types = Vec::new();
    for object_type in view.object_types() {
        let objects: Vec<_> = object_type
            .iter()
            .map(|(index, components!(position, health))| (index, *position, *health))
            .collect();

        assert_eq!(object_type.len(), objects.len());
        assert_eq!(object_type.is_empty(), objects.is_empty());
        object_types.push(objects);
    }

    assert_eq!(
        object_types,
        [
            vec![
                (first_enemy, Position(1), Health(10)),
                (second_enemy, Position(3), Health(30)),
            ],
            vec![(dog, Position(2), Health(20))],
        ]
    );
}

#[test]
fn an_object_type_without_objects_is_empty() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));

    // Covers enemies and dogs, and there is no dog.
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let lengths: Vec<_> = view
        .object_types()
        .map(|object_type| {
            (
                object_type.len(),
                object_type.is_empty(),
                object_type.iter().count(),
            )
        })
        .collect();

    assert_eq!(lengths, [(1, false, 1), (0, true, 0)]);
}

#[test]
fn an_object_types_iter_yields_the_objects_of_that_type() {
    let mut guard = TaskGuard::new();
    let container = container();
    for seed in 0..5 {
        add(&container, enemy(seed));
        add(&container, dog(seed + 100));
    }

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut object_counts = Vec::new();
    let mut nested = Vec::new();
    for object_type in view.object_types() {
        let mut objects = object_type.iter();
        for (index, components!(position, health)) in &mut objects {
            nested.push((index, *position, *health));
        }

        assert!(objects.next().is_none());
        object_counts.push(object_type.iter().count());
    }

    let mut visited = Vec::new();
    view.for_each(|index, components!(position, health)| {
        visited.push((index, *position, *health));
    });

    assert_eq!(object_counts, [5, 5]);
    assert_eq!(nested, visited);
}

#[test]
fn objects_keep_their_indices_when_others_are_removed() {
    let mut guard = TaskGuard::new();
    let container = container();
    let rocks: Vec<_> = (0..6).map(|seed| add(&container, rock(seed))).collect();

    // The components of the last rock move into the place of a removed rock.
    container.remove_later(&guard, rocks[1]);
    container.remove_later(&guard, rocks[4]);
    container.apply_pending_blocking(&mut guard);
    // Takes the slot that a removed rock left.
    let new_rock = add(&container, rock(6));

    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut seen = Vec::new();
    for object_type in view.object_types() {
        for (index, components!(yielded)) in object_type.iter() {
            let components!(by_index) = view.get(index).expect("the index names a live object");

            assert_eq!(*by_index, *yielded);
            seen.push((index, *yielded));
        }
    }
    seen.sort_by_key(|(_index, position)| position.0);

    assert_eq!(
        seen,
        [
            (rocks[0], Position(0)),
            (rocks[2], Position(2)),
            (rocks[3], Position(3)),
            (rocks[5], Position(5)),
            (new_rock, Position(6)),
        ]
    );
    assert!(view.get(rocks[1]).is_none());
    assert!(view.get(rocks[4]).is_none());
}

#[test]
fn components_from_an_object_type_can_be_kept_as_long_as_the_view() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    add(&container, rock(2));

    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    // Each `object_type` is gone when the components are read.
    let kept: Vec<_> = view
        .object_types()
        .flat_map(|object_type| object_type.iter())
        .map(|(_index, components!(position))| position)
        .collect();
    let positions: Vec<Position> = kept.iter().map(|position| **position).collect();

    assert_eq!(positions, [Position(1), Position(2)]);
}

#[test]
fn get_finds_the_components_of_one_object() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let dog = add(&container, dog(4));
    let rock = add(&container, rock(5));

    let descriptor = container.view_descriptor(component_types!(Position, Health));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();

        let components!(position, health) = view.get(enemies[1]).expect("the enemy exists");
        assert_eq!((*position, *health), (Position(2), Health(20)));

        let components!(position, health) = view.get(dog).expect("the dog exists");
        assert_eq!((*position, *health), (Position(4), Health(40)));

        assert!(view.get(rock).is_none(), "a rock has no health");
    }

    // Removing the first enemy moves the last one into its place.
    container.remove_later(&guard, enemies[0]);
    container.apply_pending_blocking(&mut guard);

    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    assert!(view.get(enemies[0]).is_none());
    let components!(position, _health) = view.get(enemies[2]).expect("the enemy exists");
    assert_eq!(*position, Position(3));
}

#[test]
fn an_object_type_of_a_view_finds_its_own_objects() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let dog = add(&container, dog(4));
    let rock = add(&container, rock(5));
    // Removing the first enemy moves the last one into its place.
    container.remove_later(&guard, enemies[0]);
    container.apply_pending_blocking(&mut guard);

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let found: Vec<_> = view
        .object_types()
        .map(|object_type| {
            [enemies[0], enemies[1], enemies[2], dog, rock].map(|index| {
                let components = object_type.get(index);
                // What the view finds, if the object is of this object type.
                if components.is_some() {
                    let components!(position, _health) = view.get(index).expect("it exists");
                    assert_eq!(
                        components.map(|components!(found, _health)| *found),
                        Some(*position)
                    );
                }

                components.map(|components!(position, health)| (*position, *health))
            })
        })
        .collect();

    assert_eq!(
        found,
        [
            // The enemies: the removed one is gone, and no dog or rock is among them.
            [
                None,
                Some((Position(2), Health(20))),
                Some((Position(3), Health(30))),
                None,
                None
            ],
            // The dogs.
            [None, None, None, Some((Position(4), Health(40))), None],
        ]
    );
}

#[test]
fn a_descriptor_covers_objects_added_after_it_was_created() {
    let mut guard = TaskGuard::new();
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Position));
    assert!(
        container
            .enter_blocking(&mut guard, &descriptor)
            .views()
            .is_empty()
    );

    let rock = add(&container, rock(3));

    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let components!(position) = view.get(rock).expect("the rock exists");
    assert_eq!(*position, Position(3));
}

#[test]
fn the_view_descriptor_macro_names_the_type_of_a_descriptor() {
    use nalfecs::{ComponentList, ViewDescriptor};

    // Fields of these types are what clippy's `type_complexity` lint reports when the list is
    // written with `ComponentList!`, from two component types on.
    struct Descriptors {
        nothing: ViewDescriptor![],
        positions: ViewDescriptor![Position],
        // With a trailing comma.
        enemies: ViewDescriptor![Position, Health, Color,],
        // With an `Option` and a type with its own brackets, which no object type has.
        unstored: ViewDescriptor![Health, Option<Color>, Vec<Position>],
    }

    type Nothing = ComponentList![];
    type Positions = ComponentList![Position];
    type Enemies = ComponentList![Position, Health, Color];
    type Unstored = ComponentList![Health, Option<Color>, Vec<Position>];

    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    add(&container, rock(2));

    let descriptors = Descriptors {
        nothing: container.view_descriptor(component_types!()),
        positions: container.view_descriptor(component_types!(Position)),
        enemies: container.view_descriptor(component_types!(Position, Health, Color)),
        unstored: container.view_descriptor(component_types!(Health, Option<Color>, Vec<Position>)),
    };
    assert_eq!(
        container
            .enter_blocking(&mut guard, &descriptors.enemies)
            .views()
            .len(),
        1
    );

    // The macro names the type that is written with `ComponentList!`.
    let Descriptors {
        nothing,
        positions,
        enemies,
        unstored,
    } = descriptors;
    let _: ViewDescriptor<Nothing> = nothing;
    let _: ViewDescriptor<Positions> = positions;
    let _: ViewDescriptor<Enemies> = enemies;
    let _: ViewDescriptor<Unstored> = unstored;
}

#[test]
fn component_list_names_the_type_that_component_types_builds() {
    let mut guard = TaskGuard::new();
    use nalfecs::{ComponentList, ViewDescriptor};

    type Nothing = ComponentList![];
    type Positions = ComponentList![Position];
    // With a trailing comma.
    type Enemies = ComponentList![Position, Health, Color,];
    // With an `Option` and a type with its own brackets, which no object type has.
    type Unstored = ComponentList![Health, Option<Color>, Vec<Position>];

    struct Descriptors {
        nothing: ViewDescriptor<Nothing>,
        positions: ViewDescriptor<Positions>,
        enemies: ViewDescriptor<Enemies>,
        unstored: ViewDescriptor<Unstored>,
    }

    let container = container();
    add(&container, enemy(1));
    add(&container, rock(2));

    let descriptors = Descriptors {
        nothing: container.view_descriptor(component_types!()),
        positions: container.view_descriptor(component_types!(Position)),
        enemies: container.view_descriptor(component_types!(Position, Health, Color,)),
        unstored: container.view_descriptor(component_types!(Health, Option<Color>, Vec<Position>)),
    };

    assert_eq!(
        container
            .enter_blocking(&mut guard, &descriptors.nothing)
            .views()
            .len(),
        2
    );
    assert_eq!(
        container
            .enter_blocking(&mut guard, &descriptors.positions)
            .views()
            .len(),
        2
    );
    assert_eq!(
        container
            .enter_blocking(&mut guard, &descriptors.enemies)
            .views()
            .len(),
        1
    );
    assert_eq!(
        container
            .enter_blocking(&mut guard, &descriptors.unstored)
            .views()
            .len(),
        0
    );
}

#[test]
fn the_views_of_a_session_can_be_nested() {
    let mut guard = TaskGuard::new();
    let container = container();
    for seed in 0..3 {
        add(&container, enemy(seed));
        add(&container, dog(seed));
    }

    let positions = container.view_descriptor(component_types!(Position));
    let healths = container.view_descriptor(component_types!(Health, Position));

    let mut pairs = 0;
    let session = container.enter_blocking(&mut guard, view_descriptors!(&positions, &healths));
    let views!(positions, healths) = session.views();
    positions.for_each(|_index, components!(position)| {
        healths.for_each(|_other, components!(_health, other_position)| {
            if *position == *other_position {
                pairs += 1;
            }
        });
    });

    // Each of the 6 objects meets the enemy and the dog with its position.
    assert_eq!(pairs, 12);
}

#[test]
fn the_views_of_a_session_are_bound_by_value_and_can_be_copied() {
    fn len_of<L: nalfecs::ComponentList>(view: nalfecs::View<'_, L>) -> usize {
        view.len()
    }

    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    add(&container, dog(2));

    let positions = container.view_descriptor(component_types!(Position));
    let healths = container.view_descriptor(component_types!(Health));

    let session = container.enter_blocking(&mut guard, view_descriptors!(&positions, &healths));
    let views!(positions, healths) = session.views();

    // Given away twice each: a name is a view, not a reference to one, and a view is `Copy`.
    assert_eq!(len_of(positions), 2);
    assert_eq!(len_of(positions), 2);
    assert_eq!(len_of(healths) + len_of(healths), 2 * healths.len());
}

#[test]
fn the_descriptors_of_a_session_can_be_listed_in_any_order() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    add(&container, dog(2));
    add(&container, rock(3));

    let positions = container.view_descriptor(component_types!(Position));
    let healths = container.view_descriptor(component_types!(Health));
    let colors = container.view_descriptor(component_types!(Color));
    let rocks = positions.on::<Rock>().expect("the container stores rocks");

    // The rocks are the last object type of the container and the first one of this list, and
    // the other object types are covered by several of its descriptors.
    {
        let session = container.enter_blocking(
            &mut guard,
            view_descriptors!(rocks, &healths, &positions, &colors),
        );
        let views!(rocks, healths, positions, colors) = session.views();
        assert_eq!(
            [rocks.len(), healths.len(), positions.len(), colors.len()],
            [1, 2, 3, 1]
        );
    }

    let session = container.enter_blocking(
        &mut guard,
        view_descriptors!(&colors, &positions, &healths, rocks),
    );
    let views!(colors, positions, healths, rocks) = session.views();
    assert_eq!(
        [colors.len(), positions.len(), healths.len(), rocks.len()],
        [1, 3, 2, 1]
    );
}

#[test]
fn a_list_of_one_descriptor_gives_the_view_of_the_descriptor() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    let rock = add(&container, rock(3));
    let positions = container.view_descriptor(component_types!(Position));

    {
        let session = container.enter_blocking(&mut guard, view_descriptors!(&positions));
        let views!(view) = session.views();
        assert_eq!(view.len(), 3);
        for (index, seed) in [(enemy, 1), (dog, 2), (rock, 3)] {
            let components!(position) = view.get(index).expect("the object is in the view");
            assert_eq!(*position, Position(seed));
        }
    }

    let rocks = positions.on::<Rock>().expect("the container stores rocks");
    let session = container.enter_blocking(&mut guard, view_descriptors!(rocks));
    let views!(view) = session.views();
    assert_eq!(view.len(), 1);
    assert!(view.get(rock).is_some());
    assert!(view.get(enemy).is_none());
}

#[test]
fn a_session_takes_any_number_of_views() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    add(&container, dog(2));
    let p = container.view_descriptor(component_types!(Position));
    let h = container.view_descriptor(component_types!(Health));

    let session = container.enter_blocking(
        &mut guard,
        view_descriptors!(&p, &h, &p, &h, &p, &h, &p, &h, &p, &h),
    );
    let views!(p0, h0, p1, h1, p2, h2, p3, h3, p4, h4) = session.views();

    let positions: [i32; 5] =
        [p0, p1, p2, p3, p4].map(|view| view.sum(|_index, components!(p)| p.0));
    let healths: [i32; 5] = [h0, h1, h2, h3, h4].map(|view| view.sum(|_index, components!(h)| h.0));
    assert_eq!(positions, [3; 5]);
    assert_eq!(healths, [30; 5]);
}

#[test]
fn a_session_without_a_descriptor_has_no_view() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let session = container.enter_blocking(&mut guard, view_descriptors!());
        let views!() = session.views();
        session.remove_later(enemy);
    }

    assert!(
        container
            .enter_blocking(&mut guard, &descriptor)
            .views()
            .is_empty()
    );
}

#[test]
fn views_read_from_several_threads_at_once() {
    let container = container();
    for seed in 0..100 {
        add(&container, enemy(seed));
    }

    let descriptor = container.view_descriptor(component_types!(Position));

    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let mut guard = TaskGuard::new();
                // The first view stays locked while the other threads lock theirs.
                let session = container.enter_blocking(&mut guard, &descriptor);
                let view = session.views();
                let sum: i32 = view.sum(|_index, components!(position)| position.0);
                assert_eq!(sum, (0..100).sum::<i32>());
            });
        }
    });
}

#[test]
fn try_enter_fails_while_an_object_type_is_locked_for_writing() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position, Health));

    std::thread::scope(|scope| {
        let (writing_sender, writing) = std::sync::mpsc::channel();
        let (release, release_receiver) = std::sync::mpsc::channel::<()>();

        // A bulk update holds the enemies for writing for as long as its closure runs.
        scope.spawn({
            let (container, descriptor) = (&container, &descriptor);
            move || {
                let mut guard = TaskGuard::new();
                container.bulk_update_later(
                    &guard,
                    descriptor,
                    move |_index, components!(_p, _h)| {
                        writing_sender.send(()).expect("the main thread waits");
                        release_receiver.recv().expect("the main thread releases");
                    },
                );
                container.apply_pending_blocking(&mut guard);
            }
        });
        writing
            .recv()
            .expect("the other thread applies its bulk update");

        assert!(matches!(
            container.try_enter(&mut guard, &descriptor),
            Err(WouldBlock)
        ));

        release.send(()).expect("the other thread waits");
    });

    let session = container
        .try_enter(&mut guard, &descriptor)
        .expect("nothing is locked for writing");
    assert_eq!(session.views().len(), 1);
}

#[test]
fn try_enter_holds_no_lock_when_it_fails() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, rock(1));
    let descriptor = container.view_descriptor(component_types!(Position));

    std::thread::scope(|scope| {
        let (writing_sender, writing) = std::sync::mpsc::channel();
        let (release, release_receiver) = std::sync::mpsc::channel::<()>();

        // A bulk update holds the rocks for writing for as long as its closure runs. No enemy
        // and no dog exists, so it holds neither of the object types before the rocks.
        scope.spawn({
            let (container, descriptor) = (&container, &descriptor);
            move || {
                let mut guard = TaskGuard::new();
                container.bulk_update_later(&guard, descriptor, move |_index, components!(_p)| {
                    writing_sender.send(()).expect("the main thread waits");
                    release_receiver.recv().expect("the main thread releases");
                });
                container.apply_pending_blocking(&mut guard);
            }
        });
        writing
            .recv()
            .expect("the other thread applies its bulk update");

        // It fails at the rocks, after the enemies and the dogs.
        assert!(matches!(
            container.try_enter(&mut guard, &descriptor),
            Err(WouldBlock)
        ));

        // Would wait forever if the enemies were still locked for reading.
        let (added_sender, added) = std::sync::mpsc::channel();
        std::thread::spawn({
            let container = container.clone();
            move || {
                let mut guard = TaskGuard::new();
                let added = container.add_blocking(&mut guard, enemy(2)).is_ok();
                // The test may have given up waiting.
                let _ = added_sender.send(added);
            }
        });
        assert_eq!(
            added.recv_timeout(std::time::Duration::from_secs(10)),
            Ok(true),
            "the failed try_enter left the enemies locked"
        );

        release.send(()).expect("the other thread waits");
    });
}

#[test]
#[should_panic(expected = "the view descriptor was created by another container")]
fn a_descriptor_of_another_container_is_rejected() {
    let mut guard = TaskGuard::new();
    let descriptor = container().view_descriptor(component_types!(Position));

    let other_container = container();
    let session = other_container.enter_blocking(&mut guard, &descriptor);
    let _view = session.views();
}

#[test]
fn components_cannot_outlive_their_view() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/view_components_outlive_view.rs");
}

#[test]
fn a_view_cannot_outlive_its_session() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/view_outlives_its_session.rs");
}

#[test]
fn a_guard_has_one_session_at_a_time() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/second_session_of_a_guard.rs");
}

/// A task that is spawned on a runtime with several threads may go on, after an `await`, on
/// another thread, and its view with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_view_can_be_held_across_an_await_in_a_spawned_task() {
    let container = container();
    for seed in 0..100 {
        add(&container, enemy(seed));
    }

    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let container = container.clone();
            tokio::spawn(async move {
                let mut guard = TaskGuard::new();
                let descriptor = container.view_descriptor(component_types!(Position));

                let session = container.enter_blocking(&mut guard, &descriptor);
                let view = session.views();
                let first = view.object_types().next().expect("the enemies are stored");
                let mut sum = 0;
                for (_index, components!(position)) in first.iter() {
                    sum += position.0;
                    // The view, and the components taken from it, live across this point.
                    tokio::task::yield_now().await;
                }

                sum
            })
        })
        .collect();

    for task in tasks {
        assert_eq!(task.await.expect("a task panicked"), (0..100).sum::<i32>());
    }
}

#[test]
fn a_view_can_be_used_and_dropped_on_another_thread() {
    let mut guard = TaskGuard::new();
    let container = container();
    for seed in 0..100 {
        add(&container, enemy(seed));
    }
    let descriptor = container.view_descriptor(component_types!(Position));

    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    std::thread::scope(|scope| {
        scope.spawn(|| assert_eq!(view.len(), 100));
    });
    std::thread::scope(|scope| {
        scope.spawn(move || assert_eq!(view.len(), 100));
    });
    drop(session);

    // The view's locks are released, and the guard is free again.
    container
        .add_blocking(&mut guard, enemy(100))
        .expect("the container stores enemies");
}
