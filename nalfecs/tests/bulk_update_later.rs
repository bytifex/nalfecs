use std::sync::{Arc, Mutex};

use nalfecs::{
    Container, Object, ObjectContainer, ObjectContainerFor, ObjectIndex, component_types,
    components,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    Red,
    Green,
}

#[nalfecs::object(container_name = "EnemyContainer")]
pub struct Enemy {
    position: Position,
    health: Health,
    color: Color,
}

// The components of an enemy, in another field order.
#[nalfecs::object(container_name = "PlayerContainer")]
pub struct Player {
    color: Color,
    health: Health,
    position: Position,
}

#[nalfecs::object(container_name = "RockContainer")]
pub struct Rock {
    position: Position,
}

fn container() -> Container {
    Container::new([
        Box::new(EnemyContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(PlayerContainer::new()),
        Box::new(RockContainer::new()),
    ])
}

fn add<T>(container: &Container, object: T) -> ObjectIndex
where
    T: Object + 'static,
    T::Container: ObjectContainerFor<T>,
{
    container
        .add(object)
        .expect("the container stores this object type")
}

fn enemy(health: i32) -> Enemy {
    Enemy {
        position: Position(0),
        health: Health(health),
        color: Color::Green,
    }
}

fn player(health: i32) -> Player {
    Player {
        color: Color::Green,
        health: Health(health),
        position: Position(0),
    }
}

/// The health and the colour of the objects in `indices` that exist.
fn healths_and_colors(
    container: &Container,
    indices: &[ObjectIndex],
) -> Vec<Option<(Health, Color)>> {
    let descriptor = container.view_descriptor(component_types!(Health, Color));
    let view = container.view(&descriptor);

    indices
        .iter()
        .map(|index| {
            view.get(*index)
                .map(|components!(health, color)| (*health, *color))
        })
        .collect()
}

#[test]
fn a_bulk_update_writes_the_components_of_every_object_of_the_view() {
    let container = container();
    let objects = [
        add(&container, enemy(5)),
        add(&container, enemy(50)),
        add(&container, player(7)),
        add(&container, player(70)),
    ];
    add(
        &container,
        Rock {
            position: Position(1),
        },
    );

    let descriptor = container.view_descriptor(component_types!(Color, Health));
    container.bulk_update_later(&descriptor, |_index, components!(mut color, mut health)| {
        if health.0 < 10 {
            color.set(Color::Red);
        }
        // Through `DerefMut`.
        health.0 += 1;
    });

    assert_eq!(
        healths_and_colors(&container, &objects),
        [
            Some((Health(6), Color::Red)),
            Some((Health(51), Color::Green)),
            Some((Health(8), Color::Red)),
            Some((Health(71), Color::Green)),
        ]
    );
}

#[test]
fn a_bulk_update_gets_the_index_of_each_object() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let player = add(&container, player(2));
    let descriptor = container.view_descriptor(component_types!(Health));

    let visited = Arc::new(Mutex::new(Vec::new()));
    container.bulk_update_later(&descriptor, {
        let visited = Arc::clone(&visited);
        move |index, components!(health)| {
            visited.lock().unwrap().push((index, *health));
        }
    });
    container.apply_pending();

    assert_eq!(
        *visited.lock().unwrap(),
        [(enemy, Health(1)), (player, Health(2))]
    );
}

#[test]
fn a_bulk_update_keeps_its_state_between_objects() {
    let container = container();
    let objects = [
        add(&container, enemy(0)),
        add(&container, enemy(0)),
        add(&container, player(0)),
    ];
    let descriptor = container.view_descriptor(component_types!(Health));

    let mut next_health = 100;
    container.bulk_update_later(&descriptor, move |_index, components!(mut health)| {
        health.set(Health(next_health));
        next_health += 1;
    });

    let healths: Vec<_> = healths_and_colors(&container, &objects)
        .into_iter()
        .map(|components| components.map(|(health, _color)| health))
        .collect();
    assert_eq!(
        healths,
        [Some(Health(100)), Some(Health(101)), Some(Health(102))]
    );
}

#[test]
fn a_bulk_update_visits_the_objects_that_exist_when_it_is_applied() {
    let container = container();
    let enemies = [1, 2, 3].map(|health| add(&container, enemy(health)));
    let descriptor = container.view_descriptor(component_types!(Health));

    let visited = Arc::new(Mutex::new(Vec::new()));
    let record_visits_later = || {
        let visited = Arc::clone(&visited);
        container.bulk_update_later(&descriptor, move |_index, components!(health)| {
            visited.lock().unwrap().push(health.0);
        });
    };

    {
        // Nothing is applied while this thread holds a view.
        let _view = container.view(&descriptor);
        record_visits_later();
        container.remove_later(enemies[0]);
        record_visits_later();
    }

    // Removing the first enemy moved the last one into its place.
    assert_eq!(*visited.lock().unwrap(), [1, 2, 3, 3, 2]);
}

#[test]
fn a_bulk_update_can_queue_operations() {
    let container = container();
    let enemies = [0, 5, 0].map(|health| add(&container, enemy(health)));
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_later(&descriptor, {
        let container = container.clone();
        move |index, components!(health)| {
            if health.0 == 0 {
                container.remove_later(index);
            }
        }
    });
    // The first call applies the bulk update, the second one the removals it queued.
    container.apply_pending();
    container.apply_pending();

    assert_eq!(
        healths_and_colors(&container, &enemies),
        [None, Some((Health(5), Color::Green)), None]
    );
}

#[test]
fn a_bulk_update_that_panics_goes_on_with_the_next_object_type() {
    let container = container();
    let objects = [
        add(&container, enemy(1)),
        add(&container, enemy(13)),
        add(&container, enemy(3)),
        add(&container, player(4)),
    ];
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_later(&descriptor, |_index, components!(mut health)| {
        assert_ne!(health.0, 13, "an unlucky health");
        health.0 += 100;
    });
    let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        container.apply_pending();
    }));
    assert!(applied.is_err());
    container.apply_pending();

    // The enemies behind the one that panicked are left out; the players are not.
    let healths: Vec<_> = healths_and_colors(&container, &objects)
        .into_iter()
        .map(|components| components.map(|(health, _color)| health.0))
        .collect();
    assert_eq!(healths, [Some(101), Some(13), Some(3), Some(104)]);
}

#[test]
fn bulk_updates_queued_by_several_threads_are_all_applied() {
    let container = container();
    let enemies: Vec<ObjectIndex> = (0..50)
        .map(|health| add(&container, enemy(health)))
        .collect();
    let descriptor = container.view_descriptor(component_types!(Health));

    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..10 {
                    container.bulk_update_later(&descriptor, |_index, components!(mut health)| {
                        health.0 += 1;
                    });
                }
            });
        }
    });
    container.apply_pending();

    let expected: Vec<_> = (0..50)
        .map(|health| Some((Health(health + 40), Color::Green)))
        .collect();
    assert_eq!(healths_and_colors(&container, &enemies), expected);
}

#[test]
fn a_bulk_update_over_no_object_type_does_nothing() {
    let container = Container::new([Box::new(RockContainer::new()) as Box<dyn ObjectContainer>]);
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_later(&descriptor, |_index, components!(_health)| {
        panic!("no object has a health");
    });
    container.apply_pending();
}

#[test]
#[should_panic(expected = "a view can't be taken while this thread applies queued operations")]
fn a_view_in_a_bulk_update_panics() {
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_later(&descriptor, {
        let container = container.clone();
        move |_index, components!(_health)| {
            let descriptor = container.view_descriptor(component_types!(Position));
            let _view = container.view(&descriptor);
        }
    });
    container.apply_pending();
}

#[test]
#[should_panic(expected = "a bulk update can't name a component type twice")]
fn a_bulk_update_rejects_a_component_type_listed_twice() {
    let container = container();
    let descriptor = container.view_descriptor(component_types!(Health, Color, Health));

    container.bulk_update_later(
        &descriptor,
        |_index, components!(_health, _color, _same)| {},
    );
}

#[test]
#[should_panic(expected = "the view descriptor was created by another container")]
fn a_bulk_update_rejects_a_descriptor_of_another_container() {
    let descriptor = container().view_descriptor(component_types!(Health));

    container().bulk_update_later(&descriptor, |_index, components!(_health)| {});
}
