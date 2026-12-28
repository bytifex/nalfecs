use std::thread;

use nalfecs::{Change, Container, Object, ObjectIndex, TaskGuard, component_types, components};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i32);

#[nalfecs::object]
pub struct Enemy {
    position: Position,
    #[tracked]
    health: Health,
}

// The components of an enemy, in another field order.
#[nalfecs::object]
pub struct Player {
    #[tracked]
    health: Health,
    position: Position,
}

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

type Healths = nalfecs::ComponentList![Health];

fn container() -> Container {
    Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Player>()
        .with_container_of::<Rock>()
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

/// The number of objects in each chunk that every object type with a position is split
/// into.
fn chunk_lens(container: &Container, chunks: usize) -> Vec<Vec<usize>> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Position));
    let session = container.enter_blocking(&mut guard, &descriptor);

    session
        .views()
        .object_types()
        .map(|object_type| {
            object_type
                .chunks(chunks)
                .map(|chunk| chunk.len())
                .collect()
        })
        .collect()
}

/// The health of every object that has one, in the order of a view.
fn healths(container: &Container) -> Vec<(ObjectIndex, i32)> {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(Health));
    let session = container.enter_blocking(&mut guard, &descriptor);

    let mut healths = Vec::new();
    session
        .views()
        .for_each(|index, components!(health)| healths.push((index, health.0)));
    healths
}

#[test]
fn the_chunks_of_an_object_type_are_of_about_the_same_size() {
    let container = Container::builder().with_container_of::<Rock>().build();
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

    // The enemies and the players have a position too, and there are none.
    assert_eq!(chunk_lens(&container, 8), [vec![], vec![], vec![1, 1, 1]]);
    assert_eq!(
        chunk_lens(&container, usize::MAX),
        [vec![], vec![], vec![1, 1, 1]]
    );
}

#[test]
fn zero_chunks_are_one_chunk() {
    let container = Container::builder().with_container_of::<Rock>().build();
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
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let rocks = view
        .object_types()
        .find(|object_type| !object_type.is_empty())
        .expect("there are rocks");

    let mut counts = Vec::new();
    for chunks in [2, 9] {
        let mut chunks = rocks.chunks(chunks);
        counts.push(chunks.len());
        let chunk = chunks.next().expect("there are objects");
        assert!(!chunk.is_empty());
        counts.push(chunks.len());
    }

    assert_eq!(counts, [2, 1, 5, 4]);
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
    let expected = healths(&container);
    let descriptor = container.view_descriptor(component_types!(Health));
    let session = container.enter_blocking(&mut guard, &descriptor);

    for chunks in [1, 2, 3, 7, 20] {
        let mut visited = Vec::new();
        for object_type in session.views().object_types() {
            for chunk in object_type.chunks(chunks) {
                let before = visited.len();
                visited.extend(
                    chunk
                        .iter()
                        .map(|(index, components!(health))| (index, health.0)),
                );
                assert_eq!(visited.len() - before, chunk.len());
            }
        }

        assert_eq!(visited, expected, "{chunks} chunks");
    }
}

#[test]
fn a_chunk_can_be_split_again() {
    let mut guard = TaskGuard::new();
    let container = container();
    for health in 0..8 {
        add(&container, enemy(health));
    }
    let descriptor = container.view_descriptor(component_types!(Health));
    let session = container.enter_blocking(&mut guard, &descriptor);

    let mut visited = Vec::new();
    for object_type in session.views().object_types() {
        for half in object_type.chunks(2) {
            for quarter in half.chunks(2) {
                visited.push(
                    quarter
                        .iter()
                        .map(|(_index, components!(health))| health.0)
                        .collect::<Vec<_>>(),
                );
            }
        }
    }

    assert_eq!(visited, [[0, 1], [2, 3], [4, 5], [6, 7]]);
}

#[test]
fn a_chunk_can_be_copied_and_read_again() {
    let mut guard = TaskGuard::new();
    let container = container();
    for health in 0..4 {
        add(&container, enemy(health));
    }
    let descriptor = container.view_descriptor(component_types!(Health));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();
    let last = view
        .object_types()
        .flat_map(|object_type| object_type.chunks(2))
        .last()
        .expect("there are objects");

    let copy = last;
    let sum = |chunk: nalfecs::Chunk<'_, Healths>| -> i32 {
        chunk
            .iter()
            .map(|(_index, components!(health))| health.0)
            .sum()
    };

    assert_eq!(sum(last), 5);
    assert_eq!(sum(copy), 5);
    assert_eq!(sum(last), 5);
}

#[test]
fn chunks_are_read_on_several_threads() {
    let mut guard = TaskGuard::new();
    let container = container();
    for health in 0..50 {
        add(&container, enemy(health));
    }
    for health in 100..103 {
        add(&container, player(health));
    }
    add(&container, rock());
    let descriptor = container.view_descriptor(component_types!(Health, Position));
    let session = container.enter_blocking(&mut guard, &descriptor);
    let view = session.views();

    let total: i32 = thread::scope(|scope| {
        let workers: Vec<_> = view
            .object_types()
            .flat_map(|object_type| object_type.chunks(4))
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|(_index, components!(health, position))| health.0 + position.0)
                        .sum::<i32>()
                })
            })
            .collect();
        // 4 chunks of enemies and 3 of players.
        assert_eq!(workers.len(), 7);

        workers
            .into_iter()
            .map(|worker| worker.join().expect("no worker panics"))
            .sum()
    });

    assert_eq!(total, (0..50).sum::<i32>() + 100 + 101 + 102);
}

#[test]
fn a_component_of_a_later_chunk_knows_its_change_and_whether_it_was_added() {
    let mut guard = TaskGuard::new();
    let container = container();
    let mut enemies: Vec<_> = (0..4)
        .map(|health| add(&container, enemy(health)))
        .collect();
    let descriptor = container.view_descriptor(component_types!(Health));
    // The descriptor has seen the four enemies as they are.
    container.enter_blocking(&mut guard, &descriptor).views();

    container.bulk_update_later(&guard, &descriptor, |_index, components!(mut health)| {
        if health.0 == 2 {
            health.0 = 20;
        }
    });
    container.apply_pending_blocking(&mut guard);
    enemies.push(add(&container, enemy(4)));

    let session = container.enter_blocking(&mut guard, &descriptor);
    let states: Vec<Vec<_>> = session
        .views()
        .object_types()
        .flat_map(|object_type| object_type.chunks(2))
        .map(|chunk| {
            chunk
                .iter()
                .map(|(index, components!(health))| (index, health.change(), health.is_added()))
                .collect()
        })
        .collect();

    assert_eq!(
        states,
        [
            vec![
                (enemies[0], Change::Unchanged, Some(false)),
                (enemies[1], Change::Unchanged, Some(false)),
                (enemies[2], Change::Changed, Some(false)),
            ],
            vec![
                (enemies[3], Change::Unchanged, Some(false)),
                (enemies[4], Change::Changed, Some(true)),
            ],
        ]
    );
}

#[test]
fn an_update_queued_through_a_later_chunk_reaches_its_object() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemies: Vec<_> = (0..6)
        .map(|health| add(&container, enemy(health)))
        .collect();
    let descriptor = container.view_descriptor(component_types!(Health));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        thread::scope(|scope| {
            for chunk in view
                .object_types()
                .flat_map(|object_type| object_type.chunks(3))
                .skip(1)
            {
                scope.spawn(move || {
                    for (_index, components!(health)) in chunk.iter() {
                        let more = health.0 + 100;
                        health.update_later(move |health| health.0 = more);
                    }
                });
            }
        });
    }

    assert_eq!(
        healths(&container),
        [
            (enemies[0], 0),
            (enemies[1], 1),
            (enemies[2], 102),
            (enemies[3], 103),
            (enemies[4], 104),
            (enemies[5], 105),
        ]
    );
}
