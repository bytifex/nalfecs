use nalfecs::{Container, Object, ObjectIndex, TaskGuard, component_types, components};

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

/// Has a colour, and may have a second one.
#[nalfecs::object]
pub struct Banner {
    color: Color,
    trim: Option<Color>,
}

struct Objects {
    container: Container,
    enemy: ObjectIndex,
    dog: ObjectIndex,
    colorless_player: ObjectIndex,
    green_player: ObjectIndex,
}

fn add<T: Object>(container: &Container, object: T) -> ObjectIndex {
    let mut guard = TaskGuard::new();
    container
        .add_blocking(&mut guard, object)
        .expect("the container stores this object type")
        .into()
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

/// The optional colour of each object in `indices`, or `None` for an object whose type has
/// no optional colour.
fn optional_colors(container: &Container, indices: &[ObjectIndex]) -> Vec<Option<Option<Color>>> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Option<Color>));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    indices
        .iter()
        .map(|index| view.get(*index).map(|components!(color)| *color))
        .collect()
}

#[test]
fn an_option_in_a_list_is_a_component_type_of_its_own() {
    let mut guard = TaskGuard::new();
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Position, Option<Color>));
    let session = objects.container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    // Only players have a component of the type `Option<Color>`.
    let mut seen = Vec::new();
    view.for_each(|index, components!(position, color)| {
        seen.push((index, *position, *color));
    });

    assert_eq!(
        seen,
        [
            (objects.colorless_player, Position(3), None),
            (objects.green_player, Position(4), Some(Color::Green)),
        ]
    );
    // Not the enemy, whose colour is a `Color`, and not the dog, which has none.
    assert!(view.get(objects.enemy).is_none());
    assert!(view.get(objects.dog).is_none());
}

#[test]
fn a_component_type_does_not_cover_its_option() {
    let mut guard = TaskGuard::new();
    let objects = objects();
    let descriptor = objects.container.view_descriptor(component_types!(Color));
    let session = objects.container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    assert_eq!(view.len(), 1);
    assert!(view.get(objects.enemy).is_some());
    assert!(view.get(objects.green_player).is_none());
}

#[test]
fn an_option_written_with_its_path_is_the_same_component_type() {
    let mut guard = TaskGuard::new();
    use nalfecs::{ComponentList, ViewDescriptor};

    let objects = objects();
    // The two ways of writing it name one list type.
    let descriptor: ViewDescriptor<ComponentList![Option<Color>]> = objects
        .container
        .view_descriptor(component_types!(core::option::Option<Color>));
    let session = objects.container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    assert_eq!(view.len(), 2);
    let components!(color) = view
        .get(objects.green_player)
        .expect("the player is covered");
    assert_eq!(*color, Some(Color::Green));
}

#[test]
fn an_optional_component_can_be_updated_later() {
    let mut guard = TaskGuard::new();
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Option<Color>));

    // A colour is given and taken away.
    objects
        .container
        .enter_blocking(&mut guard, &descriptor)
        .views()
        .for_each(|_index, components!(color)| {
            color.update_later(|color| {
                *color = match color {
                    Some(_) => None,
                    None => Some(Color::Red),
                }
            });
        });

    assert_eq!(
        optional_colors(
            &objects.container,
            &[
                objects.enemy,
                objects.dog,
                objects.colorless_player,
                objects.green_player
            ]
        ),
        [None, None, Some(Some(Color::Red)), Some(None)]
    );
}

#[test]
fn a_bulk_update_writes_optional_components() {
    let mut guard = TaskGuard::new();
    let objects = objects();
    let descriptor = objects
        .container
        .view_descriptor(component_types!(Position, Option<Color>));

    objects.container.bulk_update_later(
        &guard,
        &descriptor,
        |_index, components!(mut position, mut color)| {
            position.0 += 10;
            if color.is_none() {
                color.set(Some(Color::Red));
            }
        },
    );
    objects.container.apply_pending_blocking(&mut guard);

    assert_eq!(
        optional_colors(
            &objects.container,
            &[objects.colorless_player, objects.green_player]
        ),
        [Some(Some(Color::Red)), Some(Some(Color::Green))]
    );

    // Only the players were written.
    let positions = objects
        .container
        .view_descriptor(component_types!(Position));
    let session = objects.container.enter_blocking(&mut guard, &positions);
    let view = session.views();
    let position_of = |index| view.get(index).map(|components!(position)| *position);
    assert_eq!(position_of(objects.dog), Some(Position(2)));
    assert_eq!(position_of(objects.colorless_player), Some(Position(13)));
    assert_eq!(position_of(objects.green_player), Some(Position(14)));
}

#[test]
fn an_object_can_have_a_component_and_its_option() {
    let mut guard = TaskGuard::new();
    let container = Container::builder().with_container_of::<Banner>().build();
    let plain = add(
        &container,
        Banner {
            color: Color::Red,
            trim: None,
        },
    );
    let trimmed = add(
        &container,
        Banner {
            color: Color::Green,
            trim: Some(Color::Red),
        },
    );
    let descriptor = container.view_descriptor(component_types!(Color, Option<Color>));
    let colors_of = |guard: &mut TaskGuard, index| {
        let session = container.enter_blocking(guard, &descriptor);
        let view = session.views();
        view.get(index)
            .map(|components!(color, trim)| (*color, *trim))
    };

    assert_eq!(colors_of(&mut guard, plain), Some((Color::Red, None)));
    assert_eq!(
        colors_of(&mut guard, trimmed),
        Some((Color::Green, Some(Color::Red)))
    );

    // They are two component types, so one bulk update can write both.
    container.bulk_update_later(
        &guard,
        &descriptor,
        |_index, components!(mut color, mut trim)| {
            trim.set(Some(*color));
            color.set(Color::Green);
        },
    );

    assert_eq!(
        colors_of(&mut guard, plain),
        Some((Color::Green, Some(Color::Red)))
    );
    assert_eq!(
        colors_of(&mut guard, trimmed),
        Some((Color::Green, Some(Color::Green)))
    );
}
