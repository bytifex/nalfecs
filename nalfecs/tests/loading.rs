//! Loading the saved objects of a container.
#![cfg(feature = "serde")]

use nalfecs::{
    Change, Container, LoadError, LoadedObjectTypes, LoadedObjects, Object, ObjectIndex,
    ObjectTypes, ObjectsToSave, SavedObjectTypes, TaskGuard, component_types, components,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Size(u32);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Health(u32);

/// A component that refers to another object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Target(ObjectIndex<Rock>);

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

/// An object type that no container of these tests stores.
#[nalfecs::object]
pub struct Ghost {
    position: Position,
}

type RocksAndEnemies = ObjectTypes![Rock, Enemy];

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

fn rock(position: i32, size: u32) -> Rock {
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

/// Stores in `container` what `json` has of the object types of `L`.
fn load<L: LoadedObjectTypes>(container: &Container, json: &str) {
    let loaded: LoadedObjects<L> = serde_json::from_str(json).expect("the objects can be loaded");
    container
        .load_blocking(&mut TaskGuard::new(), loaded)
        .expect("the loaded objects fit the container");
}

/// The message of the error that loading the objects of `L` from `json` gives.
fn load_error<L: LoadedObjectTypes>(json: &str) -> String {
    match serde_json::from_str::<LoadedObjects<L>>(json) {
        Ok(_) => panic!("the objects were loaded: {json}"),
        Err(error) => error.to_string(),
    }
}

/// The position and the size of the rock that `index` refers to.
fn rock_at(container: &Container, index: impl Into<ObjectIndex>) -> Option<(i32, u32)> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Position, Size));
    let session = container.enter_blocking(&mut guard, &descriptor);

    session
        .views()
        .get(index)
        .map(|components!(position, size)| (position.0, size.0))
}

/// The positions of all rocks, sorted.
fn rock_positions(container: &Container) -> Vec<i32> {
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

/// A container with three rocks and an enemy, after a fourth rock was removed, and the
/// indices of its rocks: the two that are left of the first three, and the removed one.
fn populated() -> (Container, [ObjectIndex<Rock>; 3]) {
    let container = container();
    let first = add(&container, rock(1, 10));
    let removed = add(&container, rock(2, 20));
    let last = add(&container, rock(3, 30));
    remove(&container, removed);
    let _newest = add(&container, rock(4, 40));
    add(
        &container,
        Enemy {
            target: Target(last),
            health: Health(7),
        },
    );

    (container, [first, last, removed])
}

#[test]
fn loaded_objects_are_saved_as_they_were() {
    let (original, _rocks) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    let restored = container();
    load::<RocksAndEnemies>(&restored, &json);

    assert_eq!(saved::<RocksAndEnemies>(&restored), json);
}

#[test]
fn a_loaded_object_has_the_index_it_was_saved_with() {
    let (original, [first, last, removed]) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    let restored = container();
    load::<RocksAndEnemies>(&restored, &json);

    assert_eq!(rock_at(&restored, first), Some((1, 10)));
    assert_eq!(rock_at(&restored, last), Some((3, 30)));
    assert_eq!(rock_at(&restored, removed), None);
    assert_eq!(rock_positions(&restored), [1, 3, 4]);
}

#[test]
fn an_index_in_a_loaded_component_refers_to_the_object_it_was_saved_for() {
    let (original, [_first, last, _removed]) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    let restored = container();
    load::<RocksAndEnemies>(&restored, &json);

    let mut guard = TaskGuard::new();
    let descriptor = restored.view_descriptor(component_types!(Target));
    let session = restored.enter_blocking(&mut guard, &descriptor);
    let targets: Vec<_> =
        session
            .views()
            .fold(Vec::new(), |mut targets, _index, components!(target)| {
                targets.push(target.0);
                targets
            });
    drop(session);

    assert_eq!(targets, [last]);
    assert_eq!(rock_at(&restored, targets[0]), Some((3, 30)));
}

#[test]
fn a_container_with_loaded_objects_gives_new_objects_the_indices_the_saved_one_gives() {
    let (original, _rocks) = populated();
    let json = saved::<RocksAndEnemies>(&original);
    let restored = container();
    load::<RocksAndEnemies>(&restored, &json);

    for seed in 0..5 {
        let in_original = add(&original, rock(seed, 0));
        let in_restored = add(&restored, rock(seed, 0));

        assert_eq!(in_restored, in_original);
        if seed == 2 {
            remove(&original, in_original);
            remove(&restored, in_restored);
        }
    }
    assert_eq!(
        saved::<RocksAndEnemies>(&restored),
        saved::<RocksAndEnemies>(&original)
    );
}

#[test]
fn loading_replaces_the_objects_that_are_stored() {
    let (original, [first, _last, _removed]) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    let other = container();
    let replaced = add(&other, rock(100, 1));
    add(&other, rock(200, 2));
    // Created before the objects are loaded, and still good afterwards.
    let descriptor = other.view_descriptor(component_types!(Position));
    load::<RocksAndEnemies>(&other, &json);

    assert_eq!(rock_positions(&other), [1, 3, 4]);
    // The index of a replaced rock is the index of a loaded one now.
    assert_eq!(replaced, first);
    assert_eq!(rock_at(&other, replaced), Some((1, 10)));
    let mut guard = TaskGuard::new();
    assert_eq!(
        other.enter_blocking(&mut guard, &descriptor).views().len(),
        3
    );
}

#[test]
fn the_subscribers_to_removals_get_the_replaced_objects() {
    let (original, _rocks) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    let other = container();
    add(&other, rock(100, 1));
    add(&other, rock(200, 2));
    let mut removals = other
        .subscribe_to_removals_of::<Rock>()
        .expect("the container stores rocks");
    load::<RocksAndEnemies>(&other, &json);

    let mut replaced: Vec<_> = removals
        .drain()
        .map(|removed| removed.object().position.0)
        .collect();
    replaced.sort_unstable();
    assert_eq!(replaced, [100, 200]);
}

#[test]
fn only_the_object_types_of_the_list_are_replaced() {
    let (original, _rocks) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    let other = container();
    add(&other, rock(100, 1));
    let enemies_before = saved::<ObjectTypes![Enemy]>(&other);
    load::<ObjectTypes![Rock]>(&other, &json);

    assert_eq!(rock_positions(&other), [1, 3, 4]);
    assert_eq!(saved::<ObjectTypes![Enemy]>(&other), enemies_before);
}

#[test]
fn an_object_type_that_the_save_lacks_is_left_without_objects() {
    let (original, _rocks) = populated();
    let json = saved::<ObjectTypes![Enemy]>(&original);

    let other = container();
    add(&other, rock(100, 1));
    load::<RocksAndEnemies>(&other, &json);

    assert_eq!(rock_positions(&other), [] as [i32; 0]);
    assert_eq!(
        saved::<ObjectTypes![Enemy]>(&other),
        saved::<ObjectTypes![Enemy]>(&original)
    );
    // The object type starts over: its first object gets the first index again.
    let fresh = container();
    assert_eq!(add(&other, rock(5, 5)), add(&fresh, rock(5, 5)));
}

#[test]
fn an_object_type_and_a_field_that_the_list_lacks_are_skipped() {
    let json = concat!(
        r#"{"Ship":{"object_container":7,"indices":{"versions":[],"objects":[]},"#,
        r#""components":{}},"#,
        r#""Rock":{"object_container":0,"#,
        r#""indices":{"versions":[1],"objects":[[0,null]]},"#,
        r#""components":{"colour":["red"],"position":[7],"size":[2]}}}"#,
    );

    let restored = container();
    load::<ObjectTypes![Rock]>(&restored, json);

    assert_eq!(
        saved::<ObjectTypes![Rock]>(&restored),
        concat!(
            r#"{"Rock":{"object_container":0,"#,
            r#""indices":{"versions":[1],"objects":[[0,null]]},"#,
            r#""components":{"position":[7],"size":[2]}}}"#,
        )
    );
}

#[test]
fn the_parts_of_an_object_type_are_loaded_in_any_order() {
    let json = concat!(
        r#"{"Rock":{"components":{"size":[2,3],"position":[7,1]},"#,
        r#""indices":{"versions":[1,2,1],"objects":[[0,null],[2,null]]},"#,
        r#""object_container":0}}"#,
    );

    let restored = container();
    load::<ObjectTypes![Rock]>(&restored, json);

    assert_eq!(rock_positions(&restored), [1, 7]);
}

#[test]
fn what_can_not_be_the_objects_of_an_object_type_is_not_loaded() {
    let rock = |indices: &str, components: &str| {
        format!(
            r#"{{"Rock":{{"object_container":0,"indices":{indices},"components":{components}}}}}"#
        )
    };
    let one_index = r#"{"versions":[1],"objects":[[0,null]]}"#;
    let cases = [
        (
            rock(one_index, r#"{"position":[7]}"#),
            "missing field `size`",
        ),
        (
            rock(one_index, r#"{"position":[7],"size":[2],"position":[8]}"#),
            "duplicate field `position`",
        ),
        (
            rock(one_index, r#"{"position":[7,8],"size":[2,3]}"#),
            "`Rock` has the indices of 1 objects, but `position` of 2",
        ),
        (
            rock(one_index, r#"{"position":[7],"size":[]}"#),
            "`Rock` has the indices of 1 objects, but `size` of 0",
        ),
        (
            rock(one_index, r#"{"position":["far"],"size":[2]}"#),
            "invalid type: string \"far\"",
        ),
        (
            rock(one_index, r#"[[7],[2]]"#),
            "expected a map from the names of the fields of `Rock` to their components",
        ),
        (
            // Two objects in one slot.
            rock(
                r#"{"versions":[1],"objects":[[0,null],[0,null]]}"#,
                r#"{"position":[7,8],"size":[2,3]}"#,
            ),
            "slot 0 has more than one object",
        ),
        (
            r#"{"Rock":{"object_container":0,"components":{"position":[],"size":[]}}}"#.to_owned(),
            "missing field `indices`",
        ),
        (
            format!(
                r#"{{"Rock":{0},"Rock":{0}}}"#,
                r#"{"object_container":0,"indices":{"versions":[],"objects":[]},"components":{"position":[],"size":[]}}"#
            ),
            "duplicate field `Rock`",
        ),
        (
            "[]".to_owned(),
            "expected a map from the names of object types to their objects",
        ),
    ];

    for (json, expected) in cases {
        let error = load_error::<ObjectTypes![Rock]>(&json);
        assert!(error.contains(expected), "{json}: {error}");
    }
}

#[test]
fn objects_that_were_saved_in_another_object_container_are_refused() {
    let (original, _rocks) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    // The object types in the other order.
    let other = Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Rock>()
        .build();
    add(&other, rock(100, 1));
    let before = saved::<RocksAndEnemies>(&other);

    let loaded: LoadedObjects<RocksAndEnemies> =
        serde_json::from_str(&json).expect("the objects can be loaded");
    let error = other
        .load_blocking(&mut TaskGuard::new(), loaded)
        .expect_err("the object types have other positions");

    assert!(
        matches!(error, LoadError::SavedInAnotherObjectContainer { object_type, .. }
            if object_type.ends_with("Rock")),
        "{error:?}"
    );
    assert!(
        error
            .to_string()
            .contains("saved when it was object type 0 of its container, and it is object type 1"),
        "{error}"
    );
    // Nothing was changed.
    assert_eq!(saved::<RocksAndEnemies>(&other), before);
}

#[test]
fn an_object_type_that_the_container_does_not_store_is_an_error() {
    let other = container();
    add(&other, rock(100, 1));
    let before = saved::<RocksAndEnemies>(&other);

    let loaded: LoadedObjects<ObjectTypes![Rock, Ghost]> =
        serde_json::from_str("{}").expect("the objects can be loaded");
    let error = other
        .load_blocking(&mut TaskGuard::new(), loaded)
        .expect_err("the container stores no ghosts");

    assert!(
        matches!(error, LoadError::ObjectTypeNotStored(not_stored)
            if not_stored.object_type().ends_with("Ghost")),
        "{error:?}"
    );
    // Nothing was changed.
    assert_eq!(saved::<RocksAndEnemies>(&other), before);
}

#[test]
fn queued_operations_are_applied_before_the_objects_are_replaced() {
    let (original, [first, _last, _removed]) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    let other = container();
    let replaced = add(&other, rock(100, 1));
    assert_eq!(replaced, first);
    let mut guard = TaskGuard::new();
    // Removes the rock that is replaced, not the loaded one with the same index.
    other.remove_later(&guard, replaced);

    let loaded: LoadedObjects<RocksAndEnemies> =
        serde_json::from_str(&json).expect("the objects can be loaded");
    other
        .load_blocking(&mut guard, loaded)
        .expect("the loaded objects fit the container");

    assert_eq!(rock_at(&other, first), Some((1, 10)));
}

#[test]
fn a_loaded_object_counts_as_added_and_its_tracked_components_as_changed() {
    let (original, _rocks) = populated();
    let json = saved::<RocksAndEnemies>(&original);

    let mut guard = TaskGuard::new();
    let descriptor = original.view_descriptor(component_types!(Health));
    let changes = |guard: &mut TaskGuard| {
        let session = original.enter_blocking(guard, &descriptor);
        session
            .views()
            .fold(Vec::new(), |mut changes, _index, components!(health)| {
                changes.push((health.change(), health.is_added()));
                changes
            })
    };

    assert_eq!(changes(&mut guard), [(Change::Changed, Some(true))]);
    assert_eq!(changes(&mut guard), [(Change::Unchanged, Some(false))]);

    load::<RocksAndEnemies>(&original, &json);

    assert_eq!(changes(&mut guard), [(Change::Changed, Some(true))]);
    assert_eq!(changes(&mut guard), [(Change::Unchanged, Some(false))]);
}

/// What a rock is called now. It and its second field keep the names they are saved under.
#[nalfecs::object(name = "Rock")]
pub struct Boulder {
    position: Position,
    #[name = "size"]
    extent: Size,
}

#[test]
fn a_renamed_struct_with_the_old_names_loads_what_was_saved_before() {
    let original = Container::builder().with_container_of::<Rock>().build();
    add(&original, rock(1, 10));
    add(&original, rock(2, 20));
    let json = saved::<ObjectTypes![Rock]>(&original);

    let restored = Container::builder().with_container_of::<Boulder>().build();
    load::<ObjectTypes![Boulder]>(&restored, &json);

    assert_eq!(rock_positions(&restored), [1, 2]);
    assert_eq!(saved::<ObjectTypes![Boulder]>(&restored), json);
}

mod moon {
    /// Has the name of the rock of the tests, and another one to be saved under.
    #[nalfecs::object(name = "MoonRock")]
    pub struct Rock {
        pub size: super::Size,
    }
}

#[test]
fn two_structs_of_one_name_are_saved_together_under_their_given_names() {
    type Rocks = ObjectTypes![Rock, moon::Rock];
    let container = || {
        Container::builder()
            .with_container_of::<Rock>()
            .with_container_of::<moon::Rock>()
            .build()
    };
    let original = container();
    add(&original, rock(1, 10));
    add(&original, moon::Rock { size: Size(5) });

    let json = saved::<Rocks>(&original);
    let restored = container();
    load::<Rocks>(&restored, &json);

    assert!(json.contains(r#""Rock":{"#), "{json}");
    assert!(json.contains(r#""MoonRock":{"#), "{json}");
    assert_eq!(saved::<Rocks>(&restored), json);
}

/// A save of a game: the objects next to what the game keeps by itself.
#[derive(Serialize)]
struct Save<'a> {
    score: u32,
    objects: ObjectsToSave<'a, RocksAndEnemies>,
}

#[derive(Deserialize)]
struct LoadedSave {
    score: u32,
    objects: LoadedObjects<RocksAndEnemies>,
}

#[test]
fn the_objects_are_saved_and_loaded_as_a_field_of_a_struct() {
    let (original, _rocks) = populated();
    let mut guard = TaskGuard::new();
    let save = Save {
        score: 12,
        objects: original
            .objects_to_save_blocking(&mut guard)
            .expect("the container stores rocks and enemies"),
    };
    let json = serde_json::to_string(&save).expect("the save can be written");
    drop(save);

    let loaded: LoadedSave = serde_json::from_str(&json).expect("the save can be read");
    let restored = container();
    restored
        .load_blocking(&mut guard, loaded.objects)
        .expect("the loaded objects fit the container");

    assert_eq!(loaded.score, 12);
    assert_eq!(
        saved::<RocksAndEnemies>(&restored),
        saved::<RocksAndEnemies>(&original)
    );
}

#[test]
#[should_panic(expected = "Rock` is in the list twice")]
fn a_list_with_an_object_type_twice_panics() {
    type RocksTwice = ObjectTypes![Rock, Enemy, Rock];
    let loaded: LoadedObjects<RocksTwice> =
        serde_json::from_str("{}").expect("the objects can be loaded");

    let _ = container().load_blocking(&mut TaskGuard::new(), loaded);
}
