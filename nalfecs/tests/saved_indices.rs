//! Saving and loading the indices of objects.
#![cfg(feature = "serde")]

use nalfecs::{Container, Object, ObjectIndex, TaskGuard, component_types, components};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

/// A component that refers to another object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Target(ObjectIndex<Rock>);

// The object types derive nothing: a saved index needs no trait of its object type.

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

#[nalfecs::object]
pub struct Enemy {
    position: Position,
    target: Target,
}

fn container() -> Container {
    Container::builder()
        .with_container_of::<Rock>()
        .with_container_of::<Enemy>()
        .build()
}

fn add<T: Object>(container: &Container, object: T) -> ObjectIndex<T> {
    let mut guard = TaskGuard::new();
    container
        .add_blocking(&mut guard, object)
        .expect("the container stores this object type")
}

fn rock(position: i32) -> Rock {
    Rock {
        position: Position(position),
    }
}

/// The position of the object that `index` refers to.
fn position_of(container: &Container, index: impl Into<ObjectIndex>) -> Option<i32> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);

    session
        .views()
        .get(index)
        .map(|components!(position)| position.0)
}

fn saved(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("the value can be saved")
}

fn loaded<T: DeserializeOwned>(json: &str) -> T {
    serde_json::from_str(json).expect("the value can be loaded")
}

#[test]
fn an_index_is_saved_as_the_position_of_its_object_type_and_its_index_in_it() {
    let container = container();
    let _first_rock = add(&container, rock(1));
    let second_rock = add(&container, rock(2));
    let enemy = add(
        &container,
        Enemy {
            position: Position(3),
            target: Target(second_rock),
        },
    );

    assert_eq!(
        saved(&second_rock),
        r#"{"object_container_index":0,"object_index_in_object_container":{"index":1,"version":1}}"#
    );
    assert_eq!(
        saved(&enemy),
        r#"{"object_container_index":1,"object_index_in_object_container":{"index":0,"version":1}}"#
    );
}

#[test]
fn a_loaded_index_is_equal_to_the_saved_one_and_refers_to_the_same_object() {
    let container = container();
    let _first_rock = add(&container, rock(1));
    let second_rock = add(&container, rock(2));
    let enemy = add(
        &container,
        Enemy {
            position: Position(3),
            target: Target(second_rock),
        },
    );

    let loaded_rock: ObjectIndex<Rock> = loaded(&saved(&second_rock));
    let loaded_enemy: ObjectIndex<Enemy> = loaded(&saved(&enemy));

    assert_eq!(loaded_rock, second_rock);
    assert_eq!(loaded_enemy, enemy);
    assert_eq!(position_of(&container, loaded_rock), Some(2));
    assert_eq!(position_of(&container, loaded_enemy), Some(3));
}

#[test]
fn a_loaded_index_of_a_removed_object_refers_to_nothing() {
    let container = container();
    let removed = add(&container, rock(1));
    let json = saved(&removed);

    let mut guard = TaskGuard::new();
    container.remove_later(&guard, removed);
    container.apply_pending_blocking(&mut guard);
    // Takes the slot of the removed rock.
    let newer = add(&container, rock(2));

    let loaded_index: ObjectIndex<Rock> = loaded(&json);

    assert_eq!(position_of(&container, loaded_index), None);
    assert_eq!(position_of(&container, newer), Some(2));
}

#[test]
fn an_index_with_an_object_type_and_one_without_are_saved_alike() {
    let container = container();
    let typed = add(&container, rock(1));
    let untyped: ObjectIndex = typed.into();

    assert_eq!(saved(&typed), saved(&untyped));

    let loaded_untyped: ObjectIndex = loaded(&saved(&typed));
    let loaded_typed: ObjectIndex<Rock> = loaded(&saved(&untyped));

    assert_eq!(loaded_untyped, untyped);
    assert_eq!(loaded_typed, typed);
    assert_eq!(loaded_untyped.typed::<Rock>(&container), Some(typed));
    assert!(loaded_untyped.typed::<Enemy>(&container).is_none());
}

#[test]
fn a_component_that_holds_an_index_is_saved_with_it() {
    let container = container();
    let target = Target(add(&container, rock(1)));

    let json = saved(&target);

    assert_eq!(json, saved(&target.0));
    assert_eq!(loaded::<Target>(&json), target);
}

#[test]
fn saving_an_index_requires_no_trait_of_its_object_type() {
    fn assert_traits<T: Serialize + DeserializeOwned>() {}

    assert_traits::<ObjectIndex>();
    assert_traits::<ObjectIndex<Rock>>();
    assert_traits::<ObjectIndex<Enemy>>();
}

#[test]
fn an_index_that_lacks_a_part_is_not_loaded() {
    let error = serde_json::from_str::<ObjectIndex>(r#"{"object_container_index":0}"#)
        .expect_err("the index within the object type is missing");

    assert!(
        error
            .to_string()
            .contains("missing field `object_index_in_object_container`"),
        "{error}"
    );
}
