//! Saving the objects of a container.
#![cfg(feature = "serde")]

use nalfecs::{
    Container, Object, ObjectIndex, ObjectTypes, SavedObjectTypes, TaskGuard, component_types,
};
use serde::Serialize;

#[derive(Serialize)]
pub struct Position(f32);

#[derive(Serialize)]
pub struct Size(u32);

#[derive(Serialize)]
pub struct Health(u32);

/// A component that refers to another object.
#[derive(Serialize)]
pub struct Target(ObjectIndex<Rock>);

/// A component that can't be saved.
pub struct Sprite;

#[nalfecs::object]
pub struct Rock {
    position: Position,
    size: Size,
}

#[nalfecs::object]
pub struct Enemy {
    target: Target,
    #[tracked]
    health: Health,
}

/// An object type that can't be saved, because of its component.
#[nalfecs::object]
pub struct Effect {
    sprite: Sprite,
}

/// An object type that no container of these tests stores.
#[nalfecs::object]
pub struct Ghost {
    position: Position,
}

fn container() -> Container {
    Container::builder()
        .with_container_of::<Rock>()
        .with_container_of::<Enemy>()
        .with_container_of::<Effect>()
        .build()
}

fn add<T: Object>(container: &Container, object: T) -> ObjectIndex<T> {
    let mut guard = TaskGuard::new();
    container
        .add_blocking(&mut guard, object)
        .expect("the container stores this object type")
}

fn rock(position: f32, size: u32) -> Rock {
    Rock {
        position: Position(position),
        size: Size(size),
    }
}

fn remove(container: &Container, index: impl Into<ObjectIndex>) {
    let mut guard = TaskGuard::new();
    container.remove_later(&guard, index);
    container.apply_pending_blocking(&mut guard);
}

/// The objects of the object types of `L` as JSON.
fn saved<L: SavedObjectTypes>(container: &Container) -> String {
    let mut guard = TaskGuard::new();
    let objects = container
        .objects_to_save_blocking::<L>(&mut guard)
        .expect("the container stores every object type of the list");

    serde_json::to_string(&objects).expect("the objects can be saved")
}

/// The number of objects that have a position.
fn count_of_positions(container: &Container, guard: &mut TaskGuard) -> usize {
    let descriptor = container.view_descriptor(component_types!(Position));

    container.enter_blocking(guard, &descriptor).views().len()
}

#[test]
fn objects_are_saved_as_their_indices_and_their_components_by_field() {
    let container = container();
    let _first = add(&container, rock(7.5, 2));
    let removed = add(&container, rock(4.0, 9));
    let _last = add(&container, rock(1.0, 3));
    // The last rock takes the position of the removed one.
    remove(&container, removed);

    assert_eq!(
        saved::<ObjectTypes![Rock]>(&container),
        concat!(
            r#"{"Rock":{"object_container":0,"#,
            r#""indices":{"versions":[1,2,1],"objects":[[0,null],[2,null]]},"#,
            r#""components":{"position":[7.5,1.0],"size":[2,3]}}}"#,
        )
    );
}

#[test]
fn every_object_type_of_the_list_is_saved_in_the_order_of_the_list() {
    let container = container();
    let rock = add(&container, rock(7.5, 2));
    add(
        &container,
        Enemy {
            target: Target(rock),
            health: Health(10),
        },
    );

    // A tracked component is saved like any other.
    assert_eq!(
        saved::<ObjectTypes![Enemy, Rock]>(&container),
        concat!(
            r#"{"Enemy":{"object_container":1,"#,
            r#""indices":{"versions":[1],"objects":[[0,null]]},"#,
            r#""components":{"target":[{"object_container_index":0,"#,
            r#""object_index_in_object_container":{"index":0,"version":1}}],"health":[10]}},"#,
            r#""Rock":{"object_container":0,"#,
            r#""indices":{"versions":[1],"objects":[[0,null]]},"#,
            r#""components":{"position":[7.5],"size":[2]}}}"#,
        )
    );
}

#[test]
fn an_object_type_without_objects_is_saved_with_empty_lists() {
    assert_eq!(
        saved::<ObjectTypes![Rock]>(&container()),
        concat!(
            r#"{"Rock":{"object_container":0,"#,
            r#""indices":{"versions":[],"objects":[]},"#,
            r#""components":{"position":[],"size":[]}}}"#,
        )
    );
}

#[test]
fn an_object_type_that_is_not_in_the_list_is_not_saved() {
    let container = container();
    add(&container, rock(7.5, 2));
    add(&container, Effect { sprite: Sprite });

    let json = saved::<ObjectTypes![Rock]>(&container);

    let value: serde_json::Value = serde_json::from_str(&json).expect("it is JSON");
    let names: Vec<_> = value
        .as_object()
        .expect("the objects are saved as a map")
        .keys()
        .collect();
    assert_eq!(names, ["Rock"]);
}

#[test]
fn the_empty_list_saves_an_empty_map() {
    let container = container();
    add(&container, rock(7.5, 2));

    assert_eq!(saved::<ObjectTypes![]>(&container), "{}");
}

#[test]
fn the_objects_can_be_saved_more_than_once() {
    let container = container();
    add(&container, rock(7.5, 2));
    let mut guard = TaskGuard::new();

    let objects = container
        .objects_to_save_blocking::<ObjectTypes![Rock]>(&mut guard)
        .expect("the container stores rocks");

    let first = serde_json::to_string(&objects).expect("the objects can be saved");
    let second = serde_json::to_string(&objects).expect("the objects can be saved");
    assert_eq!(first, second);
}

#[test]
fn an_object_type_that_the_container_does_not_store_is_an_error() {
    let container = container();
    let mut guard = TaskGuard::new();

    let error = container
        .objects_to_save_blocking::<ObjectTypes![Rock, Ghost]>(&mut guard)
        .err()
        .expect("the container stores no ghosts");

    assert!(
        error.object_type().ends_with("Ghost"),
        "{}",
        error.object_type()
    );
    // Nothing stayed locked: this doesn't wait.
    container
        .add_blocking(&mut guard, rock(7.5, 2))
        .expect("the container stores rocks");
}

#[test]
fn queued_operations_are_applied_before_the_objects_are_saved() {
    let container = container();
    let removed = add(&container, rock(4.0, 9));

    let guard = TaskGuard::new();
    container.remove_later(&guard, removed);
    container
        .add_later(&guard, rock(7.5, 2))
        .expect("the container stores rocks");
    // Dropping the guard hands what it has queued over to the container.
    drop(guard);

    assert_eq!(
        saved::<ObjectTypes![Rock]>(&container),
        concat!(
            r#"{"Rock":{"object_container":0,"#,
            r#""indices":{"versions":[3],"objects":[[0,null]]},"#,
            r#""components":{"position":[7.5],"size":[2]}}}"#,
        )
    );
}

#[test]
fn the_operations_that_the_guard_has_queued_are_applied_too() {
    let container = container();
    let mut guard = TaskGuard::new();
    container
        .add_later(&guard, rock(7.5, 2))
        .expect("the container stores rocks");

    let objects = container
        .objects_to_save_blocking::<ObjectTypes![Rock]>(&mut guard)
        .expect("the container stores rocks");

    let json = serde_json::to_string(&objects).expect("the objects can be saved");
    assert!(json.contains(r#""position":[7.5]"#), "{json}");
}

#[test]
fn the_object_types_stay_locked_for_reading_until_the_objects_are_dropped() {
    let container = container();
    let rock = add(&container, rock(7.5, 2));
    let mut saving_guard = TaskGuard::new();
    let mut guard = TaskGuard::new();

    let objects = container
        .objects_to_save_blocking::<ObjectTypes![Rock]>(&mut saving_guard)
        .expect("the container stores rocks");

    // A session applies what is queued as far as that needs no waiting. The removal needs the
    // rocks for writing, so it stays queued while they are locked for reading.
    container.remove_later(&guard, rock);
    assert_eq!(count_of_positions(&container, &mut guard), 1);

    drop(objects);

    assert_eq!(count_of_positions(&container, &mut guard), 0);
}

#[test]
#[should_panic(expected = "Rock` is in the list twice")]
fn a_list_with_an_object_type_twice_panics() {
    let container = container();
    let mut guard = TaskGuard::new();

    let _ = container.objects_to_save_blocking::<ObjectTypes![Rock, Enemy, Rock]>(&mut guard);
}

mod other {
    /// Has the name of the rock of the tests, and is another object type.
    #[nalfecs::object]
    pub struct Rock {
        size: super::Size,
    }
}

#[test]
#[should_panic(expected = "would both be saved under the name `Rock`")]
fn a_list_with_two_object_types_of_one_name_panics() {
    let container = Container::builder()
        .with_container_of::<Rock>()
        .with_container_of::<other::Rock>()
        .build();
    let mut guard = TaskGuard::new();

    let _ = container.objects_to_save_blocking::<ObjectTypes![Rock, other::Rock]>(&mut guard);
}

#[derive(Serialize)]
pub struct Kind(u8);

#[nalfecs::object]
pub struct Sign {
    r#type: Kind,
}

#[test]
fn a_raw_identifier_is_saved_without_its_prefix() {
    let container = Container::builder().with_container_of::<Sign>().build();
    add(&container, Sign { r#type: Kind(4) });

    assert_eq!(
        saved::<ObjectTypes![Sign]>(&container),
        concat!(
            r#"{"Sign":{"object_container":0,"#,
            r#""indices":{"versions":[1],"objects":[[0,null]]},"#,
            r#""components":{"type":[4]}}}"#,
        )
    );
}
