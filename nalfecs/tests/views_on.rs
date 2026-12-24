use nalfecs::{
    Container, Object, ObjectIndex, OptionalComponent, TryViewOnError, component_types, components,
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

#[nalfecs::object]
pub struct Dog {
    health: Health,
    position: Position,
}

/// An object type that no container of these tests stores.
#[nalfecs::object]
pub struct Ghost {
    position: Position,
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

#[test]
fn a_view_on_an_object_type_covers_only_its_objects() {
    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));
    let dog = add(&container, dog(3));
    let descriptor = container.view_descriptor(component_types!(Position, Health));

    let view = container
        .view_on::<Enemy, _>(&descriptor)
        .expect("the container stores enemies");
    let mut objects = Vec::new();
    view.for_each(|index, components!(position, health)| {
        objects.push((index, *position, *health));
    });

    assert_eq!(
        objects,
        [
            (enemies[0], Position(1), Health(10)),
            (enemies[1], Position(2), Health(20)),
        ]
    );
    assert_eq!(view.len(), 2);
    assert!(view.get(dog).is_none());

    let view = container
        .view_on::<Dog, _>(&descriptor)
        .expect("the container stores dogs");
    let components!(position, health) = view.get(dog).expect("the dog exists");
    assert_eq!((*position, *health), (Position(3), Health(30)));
    assert_eq!(view.len(), 1);
}

#[test]
fn a_view_on_an_object_type_accepts_optional_entries_it_lacks() {
    let container = container();
    add(&container, enemy(1));
    add(&container, dog(2));
    let descriptor = container.view_descriptor(component_types!(Position, Option<Color>));

    container
        .view_on::<Enemy, _>(&descriptor)
        .expect("the container stores enemies")
        .for_each(|_index, components!(_position, color)| {
            assert!(matches!(color, OptionalComponent::Present(color) if *color == Color(1)));
        });
    container
        .view_on::<Dog, _>(&descriptor)
        .expect("the container stores dogs")
        .for_each(|_index, components!(_position, color)| {
            assert!(matches!(color, OptionalComponent::Absent));
        });
}

#[test]
fn a_view_on_an_object_type_the_container_does_not_store_fails() {
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position, Health));

    let Err(error) = container.view_on::<Ghost, _>(&descriptor) else {
        panic!("the container stores no ghosts");
    };
    assert!(error.object_type().ends_with("Ghost"));
    assert_eq!(
        error.to_string(),
        format!(
            "the container stores no objects of type `{}`",
            std::any::type_name::<Ghost>()
        )
    );

    // Without waiting too, and before any lock is asked for.
    let Err(try_error) = container.try_view_on::<Ghost, _>(&descriptor) else {
        panic!("the container stores no ghosts");
    };
    assert_eq!(try_error, TryViewOnError::ObjectTypeNotStored(error));
    assert_eq!(try_error.to_string(), error.to_string());
}

#[test]
fn updates_can_be_queued_through_a_view_on_an_object_type() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    let descriptor = container.view_descriptor(component_types!(Health));

    container
        .view_on::<Dog, _>(&descriptor)
        .expect("the container stores dogs")
        .for_each(|_index, components!(health)| {
            health.update_later(|health| health.0 += 1);
        });

    let view = container.view(&descriptor);
    let health_of = |index| view.get(index).map(|components!(health)| *health);
    assert_eq!(health_of(enemy), Some(Health(10)));
    assert_eq!(health_of(dog), Some(Health(21)));
}

#[test]
fn a_view_on_one_object_type_does_not_wait_for_another_one() {
    let container = container();
    add(&container, enemy(1));
    add(&container, dog(2));
    let descriptor = container.view_descriptor(component_types!(Health));
    let enemies_only = container.view_descriptor(component_types!(Color));

    std::thread::scope(|scope| {
        let (writing_sender, writing) = std::sync::mpsc::channel();
        let (release, release_receiver) = std::sync::mpsc::channel::<()>();

        // A bulk update holds the enemies for writing for as long as its closure runs.
        scope.spawn({
            let (container, enemies_only) = (&container, &enemies_only);
            move || {
                container.bulk_update_later(enemies_only, move |_index, components!(_color)| {
                    writing_sender.send(()).expect("the main thread waits");
                    release_receiver.recv().expect("the main thread releases");
                });
                container.apply_pending();
            }
        });
        writing
            .recv()
            .expect("the other thread applies its bulk update");

        assert!(matches!(
            container.try_view_on::<Enemy, _>(&descriptor),
            Err(TryViewOnError::WouldBlock)
        ));
        let dogs = container
            .try_view_on::<Dog, _>(&descriptor)
            .expect("the dogs are not locked");
        assert_eq!(dogs.len(), 1);
        drop(dogs);

        release.send(()).expect("the other thread waits");
    });
}

#[test]
#[should_panic(expected = "the view descriptor was created by another container")]
fn a_view_on_an_object_type_rejects_a_descriptor_of_another_container() {
    let descriptor = container().view_descriptor(component_types!(Position));

    let other_container = container();
    let _view = other_container.view_on::<Enemy, _>(&descriptor);
}

#[test]
fn a_view_on_an_object_type_needs_every_required_component() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/view_on_lacks_component.rs");
}
