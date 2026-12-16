//! `Container::lock_view_async`: waiting for locks without blocking the
//! thread, on single-threaded executors (like the web) and multi-threaded
//! ones.

use std::{sync::Arc, time::Duration};

use nalfecs::Container;

pub struct Position(pub i64);
pub struct Health(pub i64);

#[nalfecs::object]
pub struct Ball {
    position: Position,
}

#[nalfecs::object]
pub struct Enemy {
    health: Health,
}

fn container() -> Container {
    let container = Container::builder().with::<Ball>().with::<Enemy>().build();
    container
        .add_later(Ball {
            position: Position(0),
        })
        .unwrap();
    container.add_later(Enemy { health: Health(10) }).unwrap();
    container
}

fn current_thread() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
}

/// Fails the test instead of hanging it, if a wake-up is lost.
async fn within<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .expect("a waiting task was never woken")
}

/// One task holds a view across `.await`s and queues writes; the other
/// tasks on the same thread lock views anyway: an unrelated one right away,
/// one of the same object type once the queued operations can be applied,
/// after the first view is dropped. `lock_view` would panic in both.
#[test]
fn tasks_on_one_thread_wait_for_each_other_s_views() {
    let container = container();
    let local = tokio::task::LocalSet::new();
    let order = local.block_on(&current_thread(), async {
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
        let healths = container.view_descriptor(nalfecs::type_descriptors!(<Health>));

        let holder = tokio::task::spawn_local({
            let (container, positions, order) =
                (container.clone(), positions.clone(), order.clone());
            async move {
                let mut view = container.lock_view_async(&positions).await;
                order.lock().unwrap().push("holder locked");
                for (_index, position) in nalfecs::container_iter!(<Position>, &mut view) {
                    position.update_later(|position| position.0 += 1);
                }
                // Queued: the view keeps it from being applied.
                container
                    .add_later(Ball {
                        position: Position(5),
                    })
                    .unwrap();
                for _ in 0..3 {
                    tokio::task::yield_now().await;
                }
                order.lock().unwrap().push("holder done");
            }
        });
        let unrelated = tokio::task::spawn_local({
            let (container, order) = (container.clone(), order.clone());
            async move {
                let view = container.lock_view_async(&healths).await;
                assert_eq!(view.len(), 1);
                order.lock().unwrap().push("unrelated locked");
            }
        });
        let waiting = tokio::task::spawn_local({
            let (container, order) = (container.clone(), order.clone());
            async move {
                let mut view = container.lock_view_async(&positions).await;
                let mut seen: Vec<i64> = nalfecs::container_iter!(<Position>, &mut view)
                    .map(|(_index, position)| position.0)
                    .collect();
                seen.sort();
                assert_eq!(seen, [1, 5], "it waited for the holder's operations");
                order.lock().unwrap().push("waiting locked");
            }
        });
        within(async {
            holder.await.unwrap();
            unrelated.await.unwrap();
            waiting.await.unwrap();
        })
        .await;
        Arc::try_unwrap(order).unwrap().into_inner().unwrap()
    });
    assert_eq!(
        order,
        [
            "holder locked",
            "unrelated locked",
            "holder done",
            "waiting locked"
        ]
    );
}

/// A thread outside the executor writes in place: the task waits without
/// blocking its executor, and is woken when the thread is done.
#[test]
fn a_task_waits_for_a_writing_thread() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let writing = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    let healths = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

    let (container_ref, writing_ref) = (&container, &writing);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            container_ref.write(writing_ref, |_| {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });
        locked_rx.recv().unwrap();

        let local = tokio::task::LocalSet::new();
        local.block_on(&current_thread(), async {
            let waiting = tokio::task::spawn_local({
                let (container, positions) = (container.clone(), positions.clone());
                async move { container.lock_view_async(&positions).await.len() }
            });
            // It runs, finds the lock held, and waits.
            tokio::task::yield_now().await;
            assert!(!waiting.is_finished());
            // The executor is not blocked: other work runs meanwhile.
            let view = container.lock_view_async(&healths).await;
            assert_eq!(view.len(), 1);
            drop(view);
            // Only the other thread, done now, can wake it.
            release_tx.send(()).unwrap();
            assert_eq!(within(waiting).await.unwrap(), 1);
        });
    });
}

/// Views locked together, like `lock_view` takes them.
#[test]
fn views_are_locked_together() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let healths = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
    current_thread().block_on(async {
        let (positions, mut healths) = container.lock_view_async((&positions, &healths)).await;
        assert_eq!(positions.len(), 1);
        for (_index, health) in nalfecs::container_iter!(<Health>, &mut healths) {
            health.update_later(|health| health.0 -= 1);
        }
    });
    assert_eq!(
        container.component::<Health, _>(enemy(&container), |health| health.0),
        Some(9)
    );
}

fn enemy(container: &Container) -> nalfecs::ObjectIndex {
    let healths = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
    let mut view = container.lock_view(&healths);
    nalfecs::container_iter!(<Health>, &mut view)
        .map(|(enemy, _)| enemy.index())
        .next()
        .unwrap()
}

/// `try_lock_view` also takes views together.
#[test]
fn try_lock_view_takes_tuples() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let writing = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    let healths = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
    container.apply_pending();
    container.write(&writing, |_| {
        assert!(container.try_lock_view((&healths, &positions)).is_err());
    });
    assert!(container.try_lock_view((&healths, &positions)).is_ok());
}

/// Operations queued while a task holds a view are applied once it is
/// dropped; a task waiting for them sees them once it gets its view.
#[test]
fn a_waiting_task_sees_operations_applied_meanwhile() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let local = tokio::task::LocalSet::new();
    local.block_on(&current_thread(), async {
        let view = container.lock_view_async(&positions).await;
        // Queued: the view holds the balls.
        container
            .add_later(Ball {
                position: Position(5),
            })
            .unwrap();
        let waiting = tokio::task::spawn_local({
            let (container, positions) = (container.clone(), positions.clone());
            async move { container.lock_view_async(&positions).await.len() }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "it waits for the queued add");
        assert_eq!(view.len(), 1);
        drop(view);
        assert_eq!(within(waiting).await.unwrap(), 2);
    });
}

/// Many tasks on a multi-threaded executor write later, and plain threads
/// write in place, the same component. No wake-up may be lost (the test
/// would hang) and no write may be lost.
#[test]
fn contended_writers_never_lose_a_wake_up() {
    const TASKS: usize = 16;
    const THREADS: usize = 2;
    const ROUNDS: usize = 2000;

    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let both = container.view_descriptor(nalfecs::type_descriptors!(<Position, ?Health>));
    let writing = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));

    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                for _ in 0..ROUNDS {
                    container.write(&writing, |view| {
                        for (_index, position) in nalfecs::container_iter!(<mut Position>, view) {
                            position.0 += 1;
                        }
                    });
                }
            });
        }

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let tasks: Vec<_> = (0..TASKS)
                .map(|task| {
                    let (container, positions, both) =
                        (container.clone(), positions.clone(), both.clone());
                    tokio::spawn(async move {
                        for round in 0..ROUNDS {
                            // Locked between `await`s: the view is not `Send`.
                            if (task + round) % 2 == 0 {
                                let mut view = container.lock_view_async(&positions).await;
                                for (_index, position) in
                                    nalfecs::container_iter!(<Position>, &mut view)
                                {
                                    position.update_later(|position| position.0 += 1);
                                }
                            } else {
                                let mut view = container.lock_view_async(&both).await;
                                for (_index, position, _health) in
                                    nalfecs::container_iter!(<Position, ?Health>, &mut view)
                                {
                                    position.update_later(|position| position.0 += 1);
                                }
                            }
                            if round % 16 == 0 {
                                tokio::task::yield_now().await;
                            }
                        }
                    })
                })
                .collect();
            within(async {
                for task in tasks {
                    task.await.unwrap();
                }
            })
            .await;
        });
    });

    let total =
        container.component_iter::<Position, _>(|positions| positions.map(|p| p.0).sum::<i64>());
    assert_eq!(total, ((TASKS + THREADS) * ROUNDS) as i64);
}
