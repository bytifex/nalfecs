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

#[test]
fn a_view_on_an_object_type_hands_out_indices_of_that_type() {
    let mut guard = TaskGuard::new();
    let container = container();
    let first: ObjectIndex<Enemy> = container
        .add_blocking(&mut guard, enemy(1))
        .expect("the container stores enemies");
    let second = container
        .add_blocking(&mut guard, enemy(2))
        .expect("the container stores enemies");
    add(&container, dog(3));
    let descriptor = container.view_descriptor(component_types!(Position));

    let session = container.enter_blocking(
        &mut guard,
        descriptor
            .on::<Enemy>()
            .expect("the container stores enemies"),
    );
    let view = session.views();

    let mut visited: Vec<ObjectIndex<Enemy>> = Vec::new();
    view.for_each(|index, _components| visited.push(index));
    assert_eq!(visited, [first, second]);

    let iterated: Vec<ObjectIndex<Enemy>> = view
        .object_types()
        .flat_map(|object_type| object_type.iter())
        .map(|(index, _components)| index)
        .collect();
    assert_eq!(iterated, [first, second]);

    let chunked: Vec<ObjectIndex<Enemy>> = view
        .object_types()
        .flat_map(|object_type| object_type.chunks(2))
        .flat_map(|chunk| chunk.iter())
        .map(|(index, _components)| index)
        .collect();
    assert_eq!(chunked, [first, second]);

    let found: Option<ObjectIndex<Enemy>> = view
        .find(|_index, components!(position)| position.0 == 2)
        .map(|(index, _components)| index);
    assert_eq!(found, Some(second));
    assert_eq!(
        view.fold(None, |_last, index, _components| Some(index)),
        Some(second)
    );
}

#[test]
fn a_view_on_an_object_type_covers_only_its_objects() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));
    let dog = add(&container, dog(3));
    let descriptor = container.view_descriptor(component_types!(Position, Health));

    let session = container.enter_blocking(
        &mut guard,
        view_descriptors!(
            descriptor
                .on::<Enemy>()
                .expect("the container stores enemies"),
            descriptor.on::<Dog>().expect("the container stores dogs"),
        ),
    );
    let views!(view, dogs) = session.views();
    let mut objects: Vec<(ObjectIndex, Position, Health)> = Vec::new();
    view.for_each(|index, components!(position, health)| {
        objects.push((index.into(), *position, *health));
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

    let components!(position, health) = dogs.get(dog).expect("the dog exists");
    assert_eq!((*position, *health), (Position(3), Health(30)));
    assert_eq!(dogs.len(), 1);
}

#[test]
fn a_view_on_an_object_type_the_container_does_not_store_fails() {
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Position, Health));

    let Err(error) = descriptor.on::<Ghost>() else {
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
}

#[test]
fn updates_can_be_queued_through_a_view_on_an_object_type() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let dog = add(&container, dog(2));
    let descriptor = container.view_descriptor(component_types!(Health));

    let dogs = descriptor.on::<Dog>().expect("the container stores dogs");
    container
        .enter_blocking(&mut guard, dogs)
        .views()
        .for_each(|_index, components!(health)| {
            health.update_later(|health| health.0 += 1);
        });

    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let health_of = |index| view.get(index).map(|components!(health)| *health);
    assert_eq!(health_of(enemy), Some(Health(10)));
    assert_eq!(health_of(dog), Some(Health(21)));
}

#[test]
fn a_view_on_one_object_type_does_not_wait_for_another_one() {
    let mut guard = TaskGuard::new();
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
                let mut guard = TaskGuard::new();
                container.bulk_update_later(
                    &guard,
                    enemies_only,
                    move |_index, components!(_color)| {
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

        let enemies = descriptor
            .on::<Enemy>()
            .expect("the container stores enemies");
        assert!(matches!(
            container.try_enter(&mut guard, enemies),
            Err(WouldBlock)
        ));
        let dogs = descriptor.on::<Dog>().expect("the container stores dogs");
        let session = container
            .try_enter(&mut guard, dogs)
            .expect("the dogs are not locked");
        assert_eq!(session.views().len(), 1);
        drop(session);

        release.send(()).expect("the other thread waits");
    });
}

#[test]
#[should_panic(expected = "the view descriptor was created by another container")]
fn a_view_on_an_object_type_rejects_a_descriptor_of_another_container() {
    let mut guard = TaskGuard::new();
    let descriptor = container().view_descriptor(component_types!(Position));

    let other_container = container();
    let enemies = descriptor
        .on::<Enemy>()
        .expect("the container stores enemies");
    let _session = other_container.enter_blocking(&mut guard, enemies);
}

#[test]
fn a_view_on_an_object_type_needs_every_required_component() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/view_on_lacks_component.rs");
}
