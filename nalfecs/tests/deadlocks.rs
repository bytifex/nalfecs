//! Deadlocks that tasks holding views across `.await`s can run into are
//! found: whoever would close the cycle panics, instead of everyone waiting
//! forever.

use std::time::Duration;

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
    container.deferred(|deferred| {
        deferred
            .add(Ball {
                position: Position(0),
            })
            .unwrap();
        deferred.add(Enemy { health: Health(10) }).unwrap();
    });
    container
}

fn current_thread() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
}

/// Fails the test instead of hanging it.
async fn within<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .expect("the tasks deadlocked, and nobody noticed")
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// Each task holds the view the other one awaits: the one that waits last
/// panics, which drops its view, so the other one gets it.
#[test]
fn two_tasks_awaiting_each_other_s_views() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    let healths = container.view_descriptor(nalfecs::type_descriptors!(<mut Health>));
    let local = tokio::task::LocalSet::new();
    local.block_on(&current_thread(), async {
        let first = tokio::task::spawn_local({
            let (container, positions, healths) =
                (container.clone(), positions.clone(), healths.clone());
            async move {
                let _positions = container.lock_view_async(&positions).await;
                tokio::task::yield_now().await;
                let _healths = container.lock_view_async(&healths).await;
            }
        });
        let second = tokio::task::spawn_local({
            let container = container.clone();
            async move {
                let _healths = container.lock_view_async(&healths).await;
                tokio::task::yield_now().await;
                let _positions = container.lock_view_async(&positions).await;
            }
        });

        match (within(first).await, within(second).await) {
            (Err(error), Ok(())) | (Ok(()), Err(error)) => {
                let panic = error.into_panic();
                assert!(
                    panic_message(&*panic).contains("nalfecs: deadlock"),
                    "{}",
                    panic_message(&*panic)
                );
            }
            (first, second) => panic!(
                "exactly one of them panics: the first {:?}, the second {:?}",
                first.is_err(),
                second.is_err()
            ),
        }
    });
}

/// A task awaiting a view that conflicts with one it holds would wait for
/// itself.
#[test]
fn a_task_awaiting_a_view_it_holds() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let local = tokio::task::LocalSet::new();
    local.block_on(&current_thread(), async {
        let task = tokio::task::spawn_local({
            let container = container.clone();
            async move {
                let _writing = container.lock_view_async(&positions).await;
                let _reading = container.lock_view_async(&reading).await;
            }
        });
        assert!(within(task).await.unwrap_err().is_panic());
    });
}

/// Views that only read the same components do not wait for each other.
#[test]
fn a_task_awaiting_a_view_that_reads_what_it_reads() {
    let container = container();
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let local = tokio::task::LocalSet::new();
    local.block_on(&current_thread(), async {
        let first = container.lock_view_async(&reading).await;
        let second = within(container.lock_view_async(&reading)).await;
        assert_eq!((first.len(), second.len()), (1, 1));
    });
}

/// A task holds a view and awaits another one, which a thread holds part of
/// while it waits for the task's view: one of them panics, the other one
/// goes on.
#[test]
fn a_task_and_a_thread_waiting_for_each_other() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    let healths = container.view_descriptor(nalfecs::type_descriptors!(<mut Health>));
    let runtime = current_thread();
    let (task, thread) = std::thread::scope(|scope| {
        let mut thread = None;
        let task = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.block_on(async {
                let _held = container.lock_view_async(&healths).await;
                // Locks the balls' positions, then waits for the enemies'
                // health.
                thread = Some(scope.spawn(|| {
                    let views = container.lock_view((&positions, &healths));
                    drop(views);
                }));
                // Until the thread holds the positions.
                while container.try_lock_view(&positions).is_ok() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                let _positions = within(container.lock_view_async(&positions)).await;
            })
        }));
        (task, thread.take().unwrap().join())
    });
    match (task, thread) {
        (Err(panic), Ok(())) | (Ok(()), Err(panic)) => {
            assert!(
                panic_message(&*panic).contains("nalfecs: deadlock"),
                "{}",
                panic_message(&*panic)
            );
        }
        (task, thread) => panic!(
            "exactly one of them panics: the task {:?}, the thread {:?}",
            task.is_err(),
            thread.is_err()
        ),
    }
}

/// Waiting for a view a task holds, a thread is not mistaken for being in a
/// cycle with other threads queued for the same lock.
#[test]
fn threads_queued_behind_a_task_do_not_deadlock() {
    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    let local = tokio::task::LocalSet::new();
    std::thread::scope(|scope| {
        local.block_on(&current_thread(), async {
            let held = container.lock_view_async(&positions).await;
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        for (_, position) in
                            nalfecs::container_iter!(<mut Position>, positions, container)
                        {
                            position.0 += 1;
                        }
                    })
                })
                .collect();
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(held);
            for thread in threads {
                thread.join().unwrap();
            }
        });
    });
    assert_eq!(
        container.component_iter::<Position, _>(|positions| positions.map(|p| p.0).sum::<i64>()),
        4
    );
}

/// Tasks polled with `Waker::noop()` cannot be told apart, so they are not
/// checked: waiting for a view such a task holds just waits.
#[test]
fn tasks_with_noop_wakers_are_not_checked() {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    let container = container();
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
    let mut context = Context::from_waker(Waker::noop());
    let mut first = pin!(container.lock_view_async(&positions));
    let Poll::Ready(held) = first.as_mut().poll(&mut context) else {
        panic!("the positions are free");
    };
    let mut second = pin!(container.lock_view_async(&positions));
    assert!(second.as_mut().poll(&mut context).is_pending());
    drop(held);
    assert!(second.as_mut().poll(&mut context).is_ready());
}
