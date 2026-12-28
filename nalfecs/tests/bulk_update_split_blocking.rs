use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Mutex,
    thread,
};

use nalfecs::{Container, Object, ObjectIndex, TaskGuard, component_types, components};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i32);

#[nalfecs::object]
pub struct Enemy {
    position: Position,
    health: Health,
}

// The components of an enemy, in another field order.
#[nalfecs::object]
pub struct Player {
    health: Health,
    position: Position,
}

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size(i32);

/// A cloud shares no component type with the others.
#[nalfecs::object]
pub struct Cloud {
    size: Size,
}

fn container() -> Container {
    Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Player>()
        .with_container_of::<Rock>()
        .with_container_of::<Cloud>()
        .build()
}

fn add<T: Object>(container: &Container, object: T) -> ObjectIndex {
    let mut guard = TaskGuard::new();
    container
        .add_blocking(&mut guard, object)
        .expect("the container stores this object type")
        .into()
}

fn enemy(health: i32) -> Enemy {
    Enemy {
        position: Position(0),
        health: Health(health),
    }
}

fn player(health: i32) -> Player {
    Player {
        health: Health(health),
        position: Position(0),
    }
}

fn rock() -> Rock {
    Rock {
        position: Position(0),
    }
}

/// The health and the position of every object that has both, in the order of a view.
fn healths_and_positions(container: &Container) -> Vec<(ObjectIndex, i32, i32)> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Health, Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let mut objects = Vec::new();
    view.for_each(|index, components!(health, position)| {
        objects.push((index, health.0, position.0));
    });
    objects
}

/// The number of objects in each chunk that a split bulk update over the positions gives,
/// for each object type.
fn chunk_lens(container: &Container, chunks: usize) -> Vec<Vec<usize>> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Position));

    let mut lens = Vec::new();
    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        lens.push(objects.chunks(chunks).map(|chunk| chunk.len()).collect());
    });
    lens
}

#[test]
fn chunks_on_several_threads_write_the_components_of_every_object() {
    let mut guard = TaskGuard::new();
    let container = container();
    let mut expected = Vec::new();
    for health in 0..50 {
        expected.push((add(&container, enemy(health)), health * 2, health + 1));
    }
    for health in 100..103 {
        expected.push((add(&container, player(health)), health * 2, health + 1));
    }
    add(&container, rock());

    let descriptor = container.view_descriptor(component_types!(Position, Health));
    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        thread::scope(|scope| {
            for chunk in objects.chunks(4) {
                scope.spawn(move || {
                    chunk.for_each(|_index, components!(mut position, mut health)| {
                        position.set(Position(health.0 + 1));
                        // Through `DerefMut`.
                        health.0 *= 2;
                    });
                });
            }
        });
    });

    assert_eq!(healths_and_positions(&container), expected);
}

#[test]
fn the_chunks_give_each_object_once_with_its_index_in_the_order_of_a_view() {
    let mut guard = TaskGuard::new();
    let container = container();
    for health in 0..7 {
        add(&container, enemy(health));
    }
    for health in 10..12 {
        add(&container, player(health));
    }
    let descriptor = container.view_descriptor(component_types!(Health));

    let mut visited = Vec::new();
    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        for chunk in objects.chunks(3) {
            chunk.for_each(|index, components!(health)| visited.push((index, health.0)));
        }
    });

    let expected: Vec<_> = healths_and_positions(&container)
        .into_iter()
        .map(|(index, health, _position)| (index, health))
        .collect();
    assert_eq!(visited, expected);
}

#[test]
fn the_objects_of_an_object_type_can_be_updated_without_splitting() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies = [add(&container, enemy(1)), add(&container, enemy(2))];
    let descriptor = container.view_descriptor(component_types!(Health));

    let mut lens = Vec::new();
    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        lens.push(objects.len());
        objects.for_each(|_index, components!(mut health)| health.0 += 10);
    });

    assert_eq!(lens, [2]);
    assert_eq!(
        healths_and_positions(&container),
        [(enemies[0], 11, 0), (enemies[1], 12, 0)]
    );
}

#[test]
fn the_number_of_chunks_can_follow_the_number_of_objects() {
    let mut guard = TaskGuard::new();
    let container = container();
    for _ in 0..6 {
        add(&container, enemy(1));
    }
    for _ in 0..2 {
        add(&container, rock());
    }
    let descriptor = container.view_descriptor(component_types!(Position));

    let mut lens = Vec::new();
    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        // At least 3 objects in a chunk.
        let chunks = objects.len() / 3;
        lens.push(
            objects
                .chunks(chunks)
                .map(|chunk| chunk.len())
                .collect::<Vec<_>>(),
        );
    });

    assert_eq!(lens, [vec![3, 3], vec![2]]);
}

#[test]
fn a_chunk_can_be_split_again() {
    let mut guard = TaskGuard::new();
    let container = container();
    for health in 0..8 {
        add(&container, enemy(health));
    }
    let descriptor = container.view_descriptor(component_types!(Health));

    let mut visited = Vec::new();
    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        for half in objects.chunks(2) {
            for quarter in half.chunks(2) {
                let mut healths = Vec::new();
                quarter.for_each(|_index, components!(health)| healths.push(health.0));
                visited.push(healths);
            }
        }
    });

    assert_eq!(visited, [[0, 1], [2, 3], [4, 5], [6, 7]]);
}

#[test]
fn the_chunks_of_an_object_type_are_of_about_the_same_size() {
    let container = container();
    for _ in 0..10 {
        add(&container, rock());
    }

    assert_eq!(chunk_lens(&container, 1), [[10]]);
    assert_eq!(chunk_lens(&container, 2), [[5, 5]]);
    assert_eq!(chunk_lens(&container, 3), [[4, 3, 3]]);
    assert_eq!(chunk_lens(&container, 4), [[3, 3, 2, 2]]);
    assert_eq!(chunk_lens(&container, 10), [[1; 10]]);
}

#[test]
fn no_chunk_is_empty() {
    let container = container();
    for _ in 0..3 {
        add(&container, rock());
    }

    assert_eq!(chunk_lens(&container, 8), [[1, 1, 1]]);
    assert_eq!(chunk_lens(&container, usize::MAX), [[1, 1, 1]]);
}

#[test]
fn zero_chunks_are_one_chunk() {
    let container = container();
    for _ in 0..3 {
        add(&container, rock());
    }

    assert_eq!(chunk_lens(&container, 0), [[3]]);
}

#[test]
fn the_chunks_say_how_many_they_are() {
    let mut guard = TaskGuard::new();
    let container = container();
    for _ in 0..5 {
        add(&container, rock());
    }
    let descriptor = container.view_descriptor(component_types!(Position));

    let mut counts = Vec::new();
    for chunks in [2, 9] {
        container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
            let mut chunks = objects.chunks(chunks);
            counts.push(chunks.len());
            let chunk = chunks.next().expect("there are objects");
            assert!(!chunk.is_empty());
            counts.push(chunks.len());
        });
    }

    assert_eq!(counts, [2, 1, 5, 4]);
}

#[test]
fn each_object_type_that_has_objects_is_given_on_its_own() {
    let container = container();
    for _ in 0..4 {
        add(&container, enemy(1));
    }
    // No player.
    for _ in 0..2 {
        add(&container, rock());
    }

    assert_eq!(chunk_lens(&container, 2), [[2, 2], [1, 1]]);
}

#[test]
fn a_split_bulk_update_over_no_object_does_nothing() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, rock());
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_split_blocking(&mut guard, &descriptor, |_objects| {
        panic!("no object has a health");
    });
}

#[test]
fn a_chunk_that_is_not_run_leaves_its_objects_as_they_are() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies: Vec<_> = (0..4)
        .map(|health| add(&container, enemy(health)))
        .collect();
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        let first = objects.chunks(2).next().expect("there are objects");
        first.for_each(|_index, components!(mut health)| health.0 += 10);
    });

    assert_eq!(
        healths_and_positions(&container),
        [
            (enemies[0], 10, 0),
            (enemies[1], 11, 0),
            (enemies[2], 2, 0),
            (enemies[3], 3, 0),
        ]
    );
}

#[test]
fn a_split_bulk_update_does_not_apply_what_is_queued() {
    let mut guard = TaskGuard::new();
    let container = container();
    let first = add(&container, enemy(1));
    let second = add(&container, enemy(2));
    let descriptor = container.view_descriptor(component_types!(Health));
    container.remove_later(&guard, first);

    let mut visited = Vec::new();
    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        for chunk in objects.chunks(1) {
            chunk.for_each(|index, _components| visited.push(index));
        }
    });

    assert_eq!(visited, [first, second]);
}

#[test]
fn a_session_can_be_entered_after_a_split_bulk_update() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        for chunk in objects.chunks(1) {
            chunk.for_each(|_index, components!(mut health)| health.0 += 1);
        }
    });

    let session = container.enter_blocking(&mut guard, &descriptor);
    assert_eq!(session.views().len(), 1);
}

#[test]
fn a_split_bulk_update_that_panics_leaves_the_container_usable() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    let result = catch_unwind(AssertUnwindSafe(|| {
        container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
            for chunk in objects.chunks(1) {
                chunk.for_each(|_index, _components| panic!("the update fails"));
            }
        });
    }));
    assert!(result.is_err());

    // Neither the lock of the enemies nor the mark of the thread is left behind.
    add(&container, enemy(2));
    let session = container.enter_blocking(&mut guard, &descriptor);
    assert_eq!(session.views().len(), 2);
}

#[test]
fn a_thread_that_ran_a_chunk_can_enter_a_session_afterwards() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    add(&container, Cloud { size: Size(3) });
    let healths = container.view_descriptor(component_types!(Health));

    let sizes_seen = Mutex::new(Vec::new());
    container.bulk_update_split_blocking(&mut guard, &healths, |objects| {
        thread::scope(|scope| {
            for chunk in objects.chunks(1) {
                scope.spawn(|| {
                    chunk.for_each(|_index, components!(mut health)| health.0 += 1);

                    // The clouds are not locked: they have no health.
                    let mut guard = TaskGuard::new();
                    let sizes = container.view_descriptor(component_types!(Size));
                    let session = container.enter_blocking(&mut guard, &sizes);
                    session.views().for_each(|_index, components!(size)| {
                        sizes_seen.lock().expect("no thread panicked").push(*size);
                    });
                });
            }
        });
    });

    assert_eq!(*sizes_seen.lock().expect("no thread panicked"), [Size(3)]);
}

#[test]
#[should_panic(expected = "a session can't be entered while this thread applies queued operations")]
fn entering_a_session_where_the_chunks_are_given_panics() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_split_blocking(&mut guard, &descriptor, |_objects| {
        let mut guard = TaskGuard::new();
        container.enter_blocking(&mut guard, &descriptor);
    });
}

#[test]
#[should_panic(expected = "a session can't be entered while this thread applies queued operations")]
fn entering_a_session_after_running_a_chunk_on_the_calling_thread_panics() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        for chunk in objects.chunks(1) {
            chunk.for_each(|_index, _components| {});
        }

        let mut guard = TaskGuard::new();
        container.enter_blocking(&mut guard, &descriptor);
    });
}

#[test]
fn entering_a_session_in_a_chunk_on_another_thread_panics() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    let mut results = Vec::new();
    container.bulk_update_split_blocking(&mut guard, &descriptor, |objects| {
        thread::scope(|scope| {
            for chunk in objects.chunks(1) {
                let worker = scope.spawn(|| {
                    chunk.for_each(|_index, _components| {
                        let mut guard = TaskGuard::new();
                        container.enter_blocking(&mut guard, &descriptor);
                    });
                });
                results.push(worker.join());
            }
        });
    });

    let [Err(panic)] = &results[..] else {
        panic!("the one chunk panics");
    };
    let message = panic.downcast_ref::<String>().expect("a formatted message");
    assert!(
        message.contains("a session can't be entered while this thread applies queued operations"),
        "{message}"
    );
}

#[test]
#[should_panic(
    expected = "`add_blocking` can't be called while this thread applies queued operations"
)]
fn adding_an_object_where_the_chunks_are_given_panics() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_split_blocking(&mut guard, &descriptor, |_objects| {
        add(&container, enemy(2));
    });
}

#[test]
#[should_panic(
    expected = "`bulk_update_split_blocking` can't be called while this thread applies queued operations"
)]
fn a_split_bulk_update_in_a_queued_operation_panics() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health));

    container.bulk_update_later(&guard, &descriptor, {
        let (container, descriptor) = (container.clone(), descriptor.clone());
        move |_index, _components| {
            let mut guard = TaskGuard::new();
            container.bulk_update_split_blocking(&mut guard, &descriptor, |_objects| {});
        }
    });
    container.apply_pending_blocking(&mut guard);
}

#[test]
#[should_panic(expected = "a bulk update can't name a component type twice")]
fn a_split_bulk_update_rejects_a_component_type_listed_twice() {
    let mut guard = TaskGuard::new();
    let container = container();
    add(&container, enemy(1));
    let descriptor = container.view_descriptor(component_types!(Health, Health));

    container.bulk_update_split_blocking(&mut guard, &descriptor, |_objects| {});
}

#[test]
#[should_panic(expected = "the view descriptor was created by another container")]
fn a_split_bulk_update_rejects_a_descriptor_of_another_container() {
    let mut guard = TaskGuard::new();
    let container = container();
    let descriptor = self::container().view_descriptor(component_types!(Health));

    container.bulk_update_split_blocking(&mut guard, &descriptor, |_objects| {});
}
