use nalfecs::{Container, Object, ObjectIndex, WouldBlock, component_types, components};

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
    container
        .try_add(object)
        .expect("the container stores this object type")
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
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    add(&container, rock(3));

    let descriptor = container.view_descriptor(component_types!(Position, Health));

    let mut objects = Vec::new();
    container
        .view(&descriptor)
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
    let container = container();
    add(&container, enemy(1));
    add(&container, dog(2));

    let descriptor = container.view_descriptor(component_types!(Health, Color, Position));
    let view = container.view(&descriptor);

    let mut objects = Vec::new();
    view.for_each(|_index, components!(health, color, position)| {
        objects.push((*health, *color, *position));
    });

    assert_eq!(objects, [(Health(10), Color(1), Position(1))]);
}

#[test]
fn a_component_type_can_be_listed_twice() {
    let container = container();
    add(&container, dog(2));

    let descriptor = container.view_descriptor(component_types!(Position, Health, Position));

    let mut objects = Vec::new();
    container
        .view(&descriptor)
        .for_each(|_index, components!(first, health, second)| {
            objects.push((*first, *health, *second));
        });

    assert_eq!(objects, [(Position(2), Health(20), Position(2))]);
}

#[test]
fn the_empty_list_covers_every_object() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    let rock = add(&container, rock(3));

    let descriptor = container.view_descriptor(component_types!());
    let view = container.view(&descriptor);

    let mut indices = Vec::new();
    view.for_each(|index, components!()| indices.push(index));
    assert_eq!(indices, [enemy, dog, rock]);
    assert_eq!(view.len(), 3);
    assert!(!view.is_empty());
}

#[test]
fn view_without_objects_is_empty() {
    let container = container();
    add(&container, rock(3));

    let descriptor = container.view_descriptor(component_types!(Health));
    let view = container.view(&descriptor);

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
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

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
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(&descriptor);

    let mut kept = Vec::new();
    view.for_each(|_index, components!(position)| kept.push(position));
    let positions: Vec<i32> = kept.iter().map(|position| position.0).collect();

    assert_eq!(positions, [0, 1, 2, 3, 4, 100, 101, 102, 103, 104]);
}

#[test]
fn fold_hands_on_what_the_closure_returned() {
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(&descriptor);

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
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

    let healths: i32 = view.sum(|_index, components!(_position, health)| health.0);
    let positions: i64 = view.sum(|_index, components!(position, _health)| i64::from(position.0));

    assert_eq!(healths, 100 + 5100);
    assert_eq!(positions, 10 + 510);
}

#[test]
fn count_counts_the_objects_that_match() {
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(&descriptor);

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
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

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
    let container = enemies_and_dogs();
    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(&descriptor);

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
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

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
    let container = container();
    let first_enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    let second_enemy = add(&container, enemy(3));
    add(&container, rock(4));

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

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
    let container = container();
    add(&container, enemy(1));

    // Covers enemies and dogs, and there is no dog.
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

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
    let container = container();
    for seed in 0..5 {
        add(&container, enemy(seed));
        add(&container, dog(seed + 100));
    }

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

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
    let container = container();
    let rocks: Vec<_> = (0..6).map(|seed| add(&container, rock(seed))).collect();

    // The components of the last rock move into the place of a removed rock.
    container.remove_later(rocks[1]);
    container.remove_later(rocks[4]);
    container.apply_pending();
    // Takes the slot that a removed rock left.
    let new_rock = add(&container, rock(6));

    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(&descriptor);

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
    let container = container();
    add(&container, enemy(1));
    add(&container, rock(2));

    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(&descriptor);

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
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let dog = add(&container, dog(4));
    let rock = add(&container, rock(5));

    let descriptor = container.view_descriptor(component_types!(Position, Health));

    {
        let view = container.view(&descriptor);

        let components!(position, health) = view.get(enemies[1]).expect("the enemy exists");
        assert_eq!((*position, *health), (Position(2), Health(20)));

        let components!(position, health) = view.get(dog).expect("the dog exists");
        assert_eq!((*position, *health), (Position(4), Health(40)));

        assert!(view.get(rock).is_none(), "a rock has no health");
    }

    // Removing the first enemy moves the last one into its place.
    container.remove_later(enemies[0]);
    container.apply_pending();

    let view = container.view(&descriptor);
    assert!(view.get(enemies[0]).is_none());
    let components!(position, _health) = view.get(enemies[2]).expect("the enemy exists");
    assert_eq!(*position, Position(3));
}

#[test]
fn an_object_type_of_a_view_finds_its_own_objects() {
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let dog = add(&container, dog(4));
    let rock = add(&container, rock(5));
    // Removing the first enemy moves the last one into its place.
    container.remove_later(enemies[0]);
    container.apply_pending();

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);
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
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Position));
    assert!(container.view(&descriptor).is_empty());

    let rock = add(&container, rock(3));

    let view = container.view(&descriptor);
    let components!(position) = view.get(rock).expect("the rock exists");
    assert_eq!(*position, Position(3));
}

#[test]
fn component_list_names_the_type_that_component_types_builds() {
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

    assert_eq!(container.view(&descriptors.nothing).len(), 2);
    assert_eq!(container.view(&descriptors.positions).len(), 2);
    assert_eq!(container.view(&descriptors.enemies).len(), 1);
    assert_eq!(container.view(&descriptors.unstored).len(), 0);
}

#[test]
fn views_can_be_nested_on_one_thread() {
    let container = container();
    for seed in 0..3 {
        add(&container, enemy(seed));
        add(&container, dog(seed));
    }

    let positions = container.view_descriptor(component_types!(Position));
    let healths = container.view_descriptor(component_types!(Health, Position));

    let mut pairs = 0;
    container
        .view(&positions)
        .for_each(|_index, components!(position)| {
            container
                .view(&healths)
                .for_each(|_other, components!(_health, other_position)| {
                    if *position == *other_position {
                        pairs += 1;
                    }
                });
        });

    // Each of the 6 objects meets the enemy and the dog with its position.
    assert_eq!(pairs, 12);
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
                // The first view stays locked while the other threads lock theirs.
                let view = container.view(&descriptor);
                let sum: i32 = view.sum(|_index, components!(position)| position.0);
                assert_eq!(sum, (0..100).sum::<i32>());
            });
        }
    });
}

#[test]
fn try_view_fails_while_an_object_type_is_locked_for_writing() {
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
                container.bulk_update_later(descriptor, move |_index, components!(_p, _h)| {
                    writing_sender.send(()).expect("the main thread waits");
                    release_receiver.recv().expect("the main thread releases");
                });
                container.apply_pending();
            }
        });
        writing
            .recv()
            .expect("the other thread applies its bulk update");

        assert!(matches!(container.try_view(&descriptor), Err(WouldBlock)));

        release.send(()).expect("the other thread waits");
    });

    let view = container
        .try_view(&descriptor)
        .expect("nothing is locked for writing");
    assert_eq!(view.len(), 1);
}

#[test]
#[should_panic(expected = "the view descriptor was created by another container")]
fn a_descriptor_of_another_container_is_rejected() {
    let descriptor = container().view_descriptor(component_types!(Position));

    let other_container = container();
    let _view = other_container.view(&descriptor);
}

#[test]
fn components_cannot_outlive_their_view() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/view_components_outlive_view.rs");
}

#[test]
fn a_view_cannot_leave_its_thread() {
    let tests = trybuild::TestCases::new();
    // A task that is spawned on a runtime with several threads may change its thread at an
    // `await`, and the view with it.
    tests.compile_fail("tests/ui/view_held_across_await_in_spawned_task.rs");
    tests.compile_fail("tests/ui/view_used_on_another_thread.rs");
}
