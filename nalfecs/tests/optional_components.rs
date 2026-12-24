use nalfecs::{Container, Object, ObjectIndex, OptionalComponent, component_types, components};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    Red,
    Green,
}

/// Always has a colour.
#[nalfecs::object]
pub struct Enemy {
    position: Position,
    color: Color,
}

/// Has no colour.
#[nalfecs::object]
pub struct Dog {
    position: Position,
}

/// May have a colour.
#[nalfecs::object]
pub struct Player {
    position: Position,
    color: Option<Color>,
}

struct Objects {
    container: Container,
    enemy: ObjectIndex,
    dog: ObjectIndex,
    colorless_player: ObjectIndex,
    green_player: ObjectIndex,
}

fn add<T: Object>(container: &Container, object: T) -> ObjectIndex {
    container
        .try_add(object)
        .expect("the container stores this object type")
}

fn objects() -> Objects {
    let container = Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Dog>()
        .with_container_of::<Player>()
        .build();

    Objects {
        enemy: add(
            &container,
            Enemy {
                position: Position(1),
                color: Color::Red,
            },
        ),
        dog: add(
            &container,
            Dog {
                position: Position(2),
            },
        ),
        colorless_player: add(
            &container,
            Player {
                position: Position(3),
                color: None,
            },
        ),
        green_player: add(
            &container,
            Player {
                position: Position(4),
                color: Some(Color::Green),
            },
        ),
        container,
    }
}

/// The colour of each object in `indices`, as an optional view entry reads it.
fn colors(container: &Container, indices: &[ObjectIndex]) -> Vec<Option<Color>> {
    let descriptor = container.view_descriptor(component_types!(Option<Color>));
    let view = container.view(&descriptor);

    indices
        .iter()
        .map(|index| {
            let components!(color) = view.get(*index).expect("every object is covered");
            color.get().copied()
        })
        .collect()
}

#[test]
fn an_optional_entry_covers_object_types_with_the_component_with_its_option_and_without() {
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Position, Option<Color>));

    let mut seen = Vec::new();
    objects
        .container
        .view(&descriptor)
        .for_each(|index, components!(position, color)| {
            let kind = match color {
                OptionalComponent::Present(color) => format!("present {:?}", *color),
                OptionalComponent::Optional(color) => format!("optional {:?}", *color),
                OptionalComponent::Absent => "absent".to_string(),
            };
            seen.push((index, *position, kind, color.get().copied()));
        });

    assert_eq!(
        seen,
        [
            (
                objects.enemy,
                Position(1),
                "present Red".to_string(),
                Some(Color::Red)
            ),
            (objects.dog, Position(2), "absent".to_string(), None),
            (
                objects.colorless_player,
                Position(3),
                "optional None".to_string(),
                None
            ),
            (
                objects.green_player,
                Position(4),
                "optional Some(Green)".to_string(),
                Some(Color::Green)
            ),
        ]
    );
}

#[test]
fn a_list_of_only_optional_entries_covers_every_object() {
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Option<Color>));

    assert_eq!(objects.container.view(&descriptor).len(), 4);
}

#[test]
fn a_required_entry_does_not_cover_an_object_type_with_its_option() {
    let objects = objects();
    let descriptor = objects.container.view_descriptor(component_types!(Color));
    let view = objects.container.view(&descriptor);

    assert_eq!(view.len(), 1);
    assert!(view.get(objects.enemy).is_some());
    assert!(view.get(objects.green_player).is_none());
}

#[test]
fn an_option_written_with_its_path_is_a_required_entry() {
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(core::option::Option<Color>));
    let view = objects.container.view(&descriptor);

    // Only players have a component of the type `Option<Color>`.
    assert_eq!(view.len(), 2);
    let components!(color) = view
        .get(objects.green_player)
        .expect("the player is covered");
    assert_eq!(*color, Some(Color::Green));
}

#[test]
fn an_optional_component_can_be_updated_later() {
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Option<Color>));

    objects
        .container
        .view(&descriptor)
        .for_each(|_index, components!(color)| {
            match color {
                OptionalComponent::Present(color) => {
                    color.update_later(|color| *color = Color::Green)
                }
                // The field itself, so that a colour can be given and taken away.
                OptionalComponent::Optional(color) => color.update_later(|color| {
                    *color = match color {
                        Some(_) => None,
                        None => Some(Color::Red),
                    }
                }),
                OptionalComponent::Absent => {}
            }
        });

    assert_eq!(
        colors(
            &objects.container,
            &[
                objects.enemy,
                objects.dog,
                objects.colorless_player,
                objects.green_player
            ]
        ),
        [Some(Color::Green), None, Some(Color::Red), None]
    );
}

#[test]
fn a_bulk_update_writes_optional_components() {
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Position, Option<Color>));

    objects
        .container
        .bulk_update_later(&descriptor, |_index, components!(mut position, color)| {
            position.0 += 10;
            match color {
                OptionalComponent::Present(mut color) => color.set(Color::Green),
                OptionalComponent::Optional(mut color) => {
                    if color.is_none() {
                        color.set(Some(Color::Red));
                    }
                }
                OptionalComponent::Absent => {}
            }
        });

    assert_eq!(
        colors(
            &objects.container,
            &[
                objects.enemy,
                objects.dog,
                objects.colorless_player,
                objects.green_player
            ]
        ),
        [
            Some(Color::Green),
            None,
            Some(Color::Red),
            Some(Color::Green)
        ]
    );

    let positions = objects
        .container
        .view_descriptor(component_types!(Position));
    let view = objects.container.view(&positions);
    let components!(position) = view.get(objects.dog).expect("the dog exists");
    assert_eq!(*position, Position(12));
}

#[test]
#[should_panic(expected = "a bulk update can't name a component type twice")]
fn a_bulk_update_rejects_a_component_listed_as_required_and_as_optional() {
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Color, Option<Color>));

    objects
        .container
        .bulk_update_later(&descriptor, |_index, components!(_color, _same_color)| {});
}

#[test]
fn a_component_type_and_its_option_cannot_be_fields_of_one_object() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/component_type_and_its_option.rs");
}

/// What a view of `Position` and `Option<Color>` hands out for one object, as plain values.
type Seen = (ObjectIndex, Position, &'static str, Option<Color>);

fn seen(
    index: ObjectIndex,
    position: &Position,
    color: nalfecs::OptionalComponentRef<'_, Color>,
) -> Seen {
    let kind = match color {
        OptionalComponent::Present(_) => "present",
        OptionalComponent::Optional(_) => "optional",
        OptionalComponent::Absent => "absent",
    };

    (index, *position, kind, color.get().copied())
}

#[test]
fn the_methods_of_a_view_hand_out_optional_entries_as_the_object_types_store_them() {
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Position, Option<Color>));
    let view = objects.container.view(&descriptor);

    let expected = [
        (objects.enemy, Position(1), "present", Some(Color::Red)),
        (objects.dog, Position(2), "absent", None),
        (objects.colorless_player, Position(3), "optional", None),
        (
            objects.green_player,
            Position(4),
            "optional",
            Some(Color::Green),
        ),
    ];

    // The loop of the methods, which is one per way an object type stores the entry, and the
    // loop over an object type, which is the same for all of them.
    let mut visited = Vec::new();
    view.for_each(|index, components!(position, color)| {
        visited.push(seen(index, &position, color));
    });
    let mut nested = Vec::new();
    for object_type in view.object_types() {
        for (index, components!(position, color)) in object_type.iter() {
            nested.push(seen(index, &position, color));
        }
    }
    assert_eq!(visited, expected);
    assert_eq!(nested, expected);

    let folded = view.fold(
        Vec::new(),
        |mut folded, index, components!(position, color)| {
            folded.push(seen(index, &position, color));
            folded
        },
    );
    assert_eq!(folded, expected);

    let positions_of_the_colored: i32 =
        view.sum(
            |_index, components!(position, color)| {
                if color.get().is_some() { position.0 } else { 0 }
            },
        );
    assert_eq!(positions_of_the_colored, 1 + 4);
    assert_eq!(
        view.count(|_index, components!(_position, color)| color.get().is_none()),
        2
    );

    let found = view
        .find(|_index, components!(_position, color)| color.get() == Some(&Color::Green))
        .map(|(index, components!(position, color))| seen(index, &position, color));
    assert_eq!(found, Some(expected[3]));
    assert!(
        view.find(|_index, components!(position, _color)| position.0 > 4)
            .is_none()
    );

    assert!(view.any(|_index, components!(_position, color)| {
        matches!(color, OptionalComponent::Absent)
    }));
    assert!(!view.all(|_index, components!(_position, color)| color.get().is_some()));
    assert!(view.all(|_index, components!(position, _color)| position.0 > 0));
}

#[test]
fn object_types_yield_an_optional_entry_as_what_they_store() {
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Position, Option<Color>));
    let view = objects.container.view(&descriptor);

    let mut seen = Vec::new();
    for object_type in view.object_types() {
        let objects: Vec<_> = object_type
            .iter()
            .map(|(_index, components!(position, color))| {
                let color = match color {
                    OptionalComponent::Present(color) => format!("present {:?}", *color),
                    OptionalComponent::Optional(color) => format!("optional {:?}", *color),
                    OptionalComponent::Absent => "absent".to_string(),
                };

                (*position, color)
            })
            .collect();
        seen.push(objects);
    }

    assert_eq!(
        seen,
        [
            vec![(Position(1), "present Red".to_string())],
            vec![(Position(2), "absent".to_string())],
            vec![
                (Position(3), "optional None".to_string()),
                (Position(4), "optional Some(Green)".to_string()),
            ],
        ]
    );
}
