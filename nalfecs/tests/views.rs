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
    for (index, components!(position, health)) in container.view(&descriptor).iter() {
        objects.push((index, *position, *health));
    }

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
    for (_index, components!(health, color, position)) in &view {
        objects.push((*health, *color, *position));
    }

    assert_eq!(objects, [(Health(10), Color(1), Position(1))]);
}

#[test]
fn a_component_type_can_be_listed_twice() {
    let container = container();
    add(&container, dog(2));

    let descriptor = container.view_descriptor(component_types!(Position, Health, Position));

    let mut objects = Vec::new();
    for (_index, components!(first, health, second)) in container.view(&descriptor).iter() {
        objects.push((*first, *health, *second));
    }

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

    let indices: Vec<ObjectIndex> = view.iter().map(|(index, components!())| index).collect();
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
    assert!(view.iter().next().is_none());
}

#[test]
fn iterator_methods_visit_the_objects_a_loop_does() {
    let container = container();
    for seed in 0..5 {
        add(&container, enemy(seed));
        add(&container, dog(seed + 100));
    }

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

    let mut looped = Vec::new();
    for (index, components!(position, health)) in view.iter() {
        looped.push((index, *position, *health));
    }
    assert_eq!(looped.len(), 10);

    let mut visited = Vec::new();
    view.iter()
        .for_each(|(index, components!(position, health))| {
            visited.push((index, *position, *health));
        });
    assert_eq!(visited, looped);
    assert_eq!(view.iter().count(), 10);

    // Started in the middle of an object type, and after the last object.
    for taken in [2, 5, 7, 10] {
        let mut iter = view.iter();
        for _ in 0..taken {
            iter.next();
        }

        let rest: Vec<_> = iter.fold(Vec::new(), |mut rest, object| {
            let (index, components!(position, health)) = object;
            rest.push((index, *position, *health));
            rest
        });
        assert_eq!(rest, looped[taken..]);
    }
}

#[test]
fn slices_hold_the_components_of_one_object_type_each() {
    let container = container();
    let first_enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    let second_enemy = add(&container, enemy(3));
    add(&container, rock(4));

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

    let mut object_types = Vec::new();
    for slices in view.slices() {
        let components!(positions, healths) = slices.components();
        let indices: Vec<_> = (0..slices.len())
            .map(|position| slices.object_index(position))
            .collect();

        assert_eq!(slices.is_empty(), positions.is_empty());
        assert_eq!(slices.object_index(slices.len()), None);
        object_types.push((indices, positions.to_vec(), healths.to_vec()));
    }

    assert_eq!(
        object_types,
        [
            (
                vec![Some(first_enemy), Some(second_enemy)],
                vec![Position(1), Position(3)],
                vec![Health(10), Health(30)],
            ),
            (vec![Some(dog)], vec![Position(2)], vec![Health(20)]),
        ]
    );
}

#[test]
fn slices_of_an_object_type_without_objects_are_empty() {
    let container = container();
    add(&container, enemy(1));

    // Covers enemies and dogs, and there is no dog.
    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

    let lengths: Vec<_> = view
        .slices()
        .map(|slices| {
            let components!(positions, healths) = slices.components();
            (slices.len(), positions.len(), healths.len())
        })
        .collect();

    assert_eq!(lengths, [(1, 1, 1), (0, 0, 0)]);
}

#[test]
fn slices_get_the_objects_that_iter_yields() {
    let container = container();
    for seed in 0..5 {
        add(&container, enemy(seed));
        add(&container, dog(seed + 100));
    }

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

    let mut got = Vec::new();
    for slices in view.slices() {
        for position in 0..slices.len() {
            let (index, components!(position, health)) =
                slices.get(position).expect("the position is in range");
            got.push((index, *position, *health));
        }
        assert!(slices.get(slices.len()).is_none());
    }

    let yielded: Vec<_> = view
        .iter()
        .map(|(index, components!(position, health))| (index, *position, *health))
        .collect();

    assert_eq!(got.len(), 10);
    assert_eq!(got, yielded);
}

#[test]
fn slices_iter_yields_the_objects_of_one_object_type() {
    let container = container();
    for seed in 0..5 {
        add(&container, enemy(seed));
        add(&container, dog(seed + 100));
    }

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    let view = container.view(&descriptor);

    let mut object_counts = Vec::new();
    let mut nested = Vec::new();
    for slices in view.slices() {
        let mut objects = slices.iter();
        for (index, components!(position, health)) in &mut objects {
            nested.push((index, *position, *health));
        }

        assert!(objects.next().is_none());
        object_counts.push(slices.iter().count());
    }

    let yielded: Vec<_> = view
        .iter()
        .map(|(index, components!(position, health))| (index, *position, *health))
        .collect();

    assert_eq!(object_counts, [5, 5]);
    assert_eq!(nested, yielded);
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
    for slices in view.slices() {
        for position in 0..slices.len() {
            let index = slices
                .object_index(position)
                .expect("the position is in range");
            let (index_of_object, components!(at_position)) =
                slices.get(position).expect("the position is in range");
            let components!(by_index) = view.get(index).expect("the index names a live object");

            assert_eq!(index_of_object, index);
            assert_eq!(*by_index, *at_position);
            seen.push((index, *at_position));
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
fn a_slice_can_be_kept_as_long_as_its_view() {
    let container = container();
    add(&container, enemy(1));
    add(&container, rock(2));

    let descriptor = container.view_descriptor(component_types!(Position));
    let view = container.view(&descriptor);

    let slices: Vec<&[Position]> = view
        .slices()
        .map(|slices| {
            let components!(positions) = slices.components();
            positions.as_slice()
        })
        .collect();

    // Enemies, dogs and rocks have a position, and there is no dog.
    assert_eq!(slices, [&[Position(1)][..], &[], &[Position(2)]]);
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
    // With a trailing comma, an optional entry and a type with its own brackets.
    type Everything = ComponentList![Health, Option<Color>, Option<Vec<Position>>,];

    struct Descriptors {
        nothing: ViewDescriptor<Nothing>,
        positions: ViewDescriptor<Positions>,
        everything: ViewDescriptor<Everything>,
    }

    let container = container();
    add(&container, enemy(1));
    add(&container, rock(2));

    let descriptors = Descriptors {
        nothing: container.view_descriptor(component_types!()),
        positions: container.view_descriptor(component_types!(Position)),
        everything: container.view_descriptor(component_types!(
            Health,
            Option<Color>,
            Option<Vec<Position>>,
        )),
    };

    assert_eq!(container.view(&descriptors.nothing).len(), 2);
    assert_eq!(container.view(&descriptors.positions).len(), 2);
    assert_eq!(container.view(&descriptors.everything).len(), 1);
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
    for (_index, components!(position)) in container.view(&positions).iter() {
        for (_other, components!(_health, other_position)) in container.view(&healths).iter() {
            if *position == *other_position {
                pairs += 1;
            }
        }
    }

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
                let sum: i32 = view
                    .iter()
                    .map(|(_index, components!(position))| position.0)
                    .sum();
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
