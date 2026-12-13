use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use nalfecs::{ComponentAccess, WouldBlock};

#[derive(Debug, PartialEq)]
pub struct Pos(pub u64);
#[derive(Debug, PartialEq)]
pub struct Vel(pub u64);
#[derive(Debug, PartialEq)]
pub struct Tag(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
    vel: Vel,
}

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    pos: Pos,
    tag: Tag,
}

fn bx(id: u64) -> Bx {
    Bx {
        pos: Pos(id),
        vel: Vel(id),
    }
}

fn ball(id: u64) -> Ball {
    Ball {
        pos: Pos(id),
        tag: Tag(id),
    }
}

fn container() -> nalfecs::Container {
    nalfecs::Container::new([
        Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
        Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
    ])
}

fn pos_count(container: &nalfecs::Container) -> usize {
    container.component_iter::<Pos, _>(|iter| iter.count())
}

fn get_box(container: &nalfecs::Container, index: nalfecs::ObjectIndex) -> Option<(u64, u64)> {
    let view_desc = container.view_descriptor(&[
        ComponentAccess::immutable::<Pos>(),
        ComponentAccess::immutable::<Vel>(),
    ]);
    let mut view = container.lock_view_for_object(&view_desc, index);
    nalfecs::container_get!(<Pos, Vel>, &mut view, index).map(|(pos, vel)| (pos.0, vel.0))
}

#[test]
fn adds_become_visible_when_the_scope_ends() {
    let container = container();

    let index = container.deferred(|deferred| {
        let index = deferred.add(bx(7)).unwrap();
        assert_eq!(pos_count(&container), 0);
        assert_eq!(get_box(&container, index), None);
        index
    });

    assert_eq!(pos_count(&container), 1);
    assert_eq!(get_box(&container, index), Some((7, 7)));
}

#[test]
fn indices_stay_distinct_across_scopes_and_slot_reuse() {
    let container = container();
    let mut expected = Vec::new();

    for round in 0..10u64 {
        container.deferred(|deferred| {
            for id in round * 5..round * 5 + 5 {
                expected.push((deferred.add(bx(id)).unwrap(), id));
            }
            // Free some slots so later rounds reuse them.
            if round % 2 == 1 {
                let (index, _) = expected.remove(0);
                assert!(deferred.remove::<Bx>(index));
            }
        });
    }

    assert_eq!(pos_count(&container), expected.len());
    for (index, id) in expected {
        assert_eq!(get_box(&container, index), Some((id, id)));
    }
}

#[test]
fn queuing_inside_iteration() {
    let container = container();
    let indices: Vec<_> =
        container.deferred(|deferred| (0..10).map(|id| deferred.add(bx(id)).unwrap()).collect());

    let view_desc = container.view_descriptor(&[
        ComponentAccess::immutable::<Pos>(),
        ComponentAccess::mutable::<Vel>(),
    ]);
    container.deferred(|deferred| {
        let mut view = container.lock_view(&view_desc);
        for (index, pos, vel) in nalfecs::container_iter!(<Pos, mut Vel>, &mut view) {
            vel.0 += 100;
            if pos.0.is_multiple_of(2) {
                assert!(deferred.remove::<Bx>(index));
            } else {
                let _ = deferred.add(bx(pos.0 + 1000)).unwrap();
            }
        }
        drop(view);

        // Nothing applied before the scope ends.
        assert_eq!(pos_count(&container), 10);
    });

    assert_eq!(pos_count(&container), 10);
    for (id, index) in indices.into_iter().enumerate() {
        let id = id as u64;
        if id.is_multiple_of(2) {
            assert_eq!(get_box(&container, index), None);
        } else {
            assert_eq!(get_box(&container, index), Some((id, id + 100)));
        }
    }
}

#[test]
fn removing_an_object_added_in_the_same_scope() {
    let container = container();
    let index = container.deferred(|deferred| {
        let index = deferred.add(bx(3)).unwrap();
        assert!(deferred.remove::<Bx>(index));
        index
    });

    assert_eq!(pos_count(&container), 0);
    assert!(!container.deferred(|deferred| deferred.remove::<Bx>(index)));
}

#[test]
fn removing_twice_removes_once() {
    let container = container();
    let index = container.deferred(|deferred| deferred.add(bx(3)).unwrap());
    let other = container.deferred(|deferred| deferred.add(bx(4)).unwrap());

    container.deferred(|deferred| {
        assert!(deferred.remove::<Bx>(index));
        assert!(deferred.remove::<Bx>(index));
    });

    assert_eq!(pos_count(&container), 1);
    assert_eq!(get_box(&container, other), Some((4, 4)));
}

#[test]
fn remove_of_unknown_index_returns_false() {
    let container = container();
    let index = container.deferred(|deferred| deferred.add(bx(1)).unwrap());
    container.deferred(|deferred| assert!(deferred.remove::<Bx>(index)));

    let ball = container.deferred(|deferred| deferred.add(ball(2)).unwrap());
    container.deferred(|deferred| {
        assert!(!deferred.remove::<Bx>(index), "stale index");
        assert!(!deferred.remove::<Bx>(ball), "index of another object type");
    });
    assert_eq!(pos_count(&container), 1);
}

#[test]
fn several_object_types_in_one_scope() {
    let container = container();
    container.deferred(|deferred| {
        let _ = deferred.add(bx(1)).unwrap();
        let _ = deferred.add(ball(2)).unwrap();
    });
    assert_eq!(pos_count(&container), 2);
}

#[test]
fn nested_scope_applies_what_is_queued_so_far() {
    let container = container();
    container.deferred(|outer| {
        let _ = outer.add(bx(1)).unwrap();
        container.deferred(|inner| {
            let _ = inner.add(bx(2)).unwrap();
        });
        assert_eq!(pos_count(&container), 2);
        let _ = outer.add(bx(3)).unwrap();
    });
    assert_eq!(pos_count(&container), 3);
}

#[test]
fn operations_of_a_panicking_scope_are_applied_by_the_next_scope() {
    let container = container();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        container.deferred(|deferred| {
            let _ = deferred.add(bx(1)).unwrap();
            panic!("the scope failed");
        })
    }));
    assert!(result.is_err());
    assert_eq!(pos_count(&container), 0);

    container.deferred(|_deferred| {});
    assert_eq!(pos_count(&container), 1);
}

#[test]
fn scoped_threads_can_queue_into_the_same_scope() {
    let container = container();
    container.deferred(|deferred| {
        std::thread::scope(|scope| {
            for thread_id in 0..4 {
                scope.spawn(move || {
                    for id in 0..25 {
                        let _ = deferred.add(bx(thread_id * 100 + id)).unwrap();
                    }
                });
            }
        });
    });
    assert_eq!(pos_count(&container), 100);
}

#[test]
fn try_lock_view_fails_instead_of_waiting() {
    let container = container();
    container.deferred(|deferred| {
        let _ = deferred.add(bx(1)).unwrap();
    });

    let pos_desc = container.view_descriptor(&[ComponentAccess::mutable::<Pos>()]);
    let view = container.lock_view(&pos_desc);
    assert!(matches!(
        container.try_lock_view(&pos_desc),
        Err(WouldBlock)
    ));

    // A view on other components does not conflict.
    let vel_desc = container.view_descriptor(&[ComponentAccess::immutable::<Vel>()]);
    assert!(container.try_lock_view(&vel_desc).is_ok());
    drop(view);

    assert!(container.try_lock_view(&pos_desc).is_ok());
}

#[test]
fn view_spanning_several_object_containers_is_not_a_nested_view() {
    let container = container();
    container.deferred(|deferred| {
        let _ = deferred.add(bx(1)).unwrap();
        let _ = deferred.add(ball(2)).unwrap();
    });

    assert_eq!(pos_count(&container), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deferred_async_in_spawned_tasks() {
    let container = Arc::new(container());

    let tasks: Vec<_> = (0..4)
        .map(|task_id| {
            let container = container.clone();
            tokio::spawn(async move {
                container
                    .deferred_async(async |deferred| {
                        let mut indices = Vec::new();
                        for id in 0..25 {
                            indices.push(deferred.add(bx(task_id * 100 + id)).unwrap());
                            tokio::task::yield_now().await;
                        }
                        indices
                    })
                    .await
            })
        })
        .collect();

    let mut indices = Vec::new();
    for task in tasks {
        indices.extend(task.await.unwrap());
    }
    assert_eq!(pos_count(&container), 100);

    container
        .deferred_async(async |deferred| {
            for index in indices {
                assert!(deferred.remove::<Bx>(index));
            }
        })
        .await;
    assert_eq!(pos_count(&container), 0);
}

/// While another thread holds a view, the end of a `deferred_async` scope
/// has to wait. It must yield instead of blocking, so other tasks on the same
/// (single) executor thread keep running.
#[test]
fn deferred_async_does_not_block_the_executor() {
    let container = Arc::new(container());
    let view_held = Arc::new(Barrier::new(2));
    let release_view = Arc::new(AtomicBool::new(false));

    let holder = {
        let (container, view_held, release_view) =
            (container.clone(), view_held.clone(), release_view.clone());
        std::thread::spawn(move || {
            let view_desc = container.view_descriptor(&[ComponentAccess::mutable::<Pos>()]);
            let view = container.lock_view(&view_desc);
            view_held.wait();
            while !release_view.load(Ordering::Relaxed) {
                std::thread::yield_now();
            }
            drop(view);
        })
    };
    view_held.wait();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let ticks = Arc::new(AtomicUsize::new(0));
    runtime.block_on(async {
        let ticker = {
            let (ticks, release_view) = (ticks.clone(), release_view.clone());
            tokio::spawn(async move {
                // Releases the other thread's view after ticking a while,
                // which only happens if the executor is not blocked.
                while ticks.fetch_add(1, Ordering::Relaxed) < 100 {
                    tokio::task::yield_now().await;
                }
                release_view.store(true, Ordering::Relaxed);
            })
        };

        container
            .deferred_async(async |deferred| {
                let _ = deferred.add(bx(1)).unwrap();
            })
            .await;
        ticker.await.unwrap();
    });
    holder.join().unwrap();

    assert!(ticks.load(Ordering::Relaxed) >= 100);
    assert_eq!(pos_count(&container), 1);
}

#[test]
fn cancelled_deferred_async_is_applied_by_the_next_scope() {
    let container = container();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();

    runtime.block_on(async {
        let scope = container.deferred_async(async |deferred| {
            let _ = deferred.add(bx(1)).unwrap();
            std::future::pending::<()>().await;
        });
        tokio::select! {
            biased;
            _ = scope => unreachable!("the scope never finishes"),
            _ = tokio::task::yield_now() => {}
        }
    });
    assert_eq!(pos_count(&container), 0);

    container.deferred(|_deferred| {});
    assert_eq!(pos_count(&container), 1);
}

mod deadlock_detection {
    use super::*;

    #[test]
    #[should_panic(
        expected = "ending a `Container::deferred` scope while this thread holds a component view"
    )]
    fn scope_ending_while_holding_a_view_panics() {
        let container = container();
        let view_desc = container.view_descriptor(&[ComponentAccess::immutable::<Tag>()]);
        let _view = container.lock_view(&view_desc);
        container.deferred(|deferred| {
            let _ = deferred.add(bx(1));
        });
    }

    #[test]
    #[should_panic(
        expected = "ending a `Container::deferred_async` scope while this thread holds a component view"
    )]
    fn deferred_async_blocked_by_its_own_view_panics() {
        let container = container();
        let view_desc = container.view_descriptor(&[ComponentAccess::mutable::<Pos>()]);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let _view = container.lock_view(&view_desc);
            container
                .deferred_async(async |deferred| {
                    let _ = deferred.add(bx(1));
                })
                .await;
        });
    }

    #[test]
    fn deferred_async_with_an_unrelated_view_held_completes() {
        let container = container();
        // `Tag` only exists in the ball container; the add goes to the box
        // container, so applying it is not blocked by the view.
        let view_desc = container.view_descriptor(&[ComponentAccess::mutable::<Tag>()]);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let view = container.lock_view(&view_desc);
            container
                .deferred_async(async |deferred| {
                    let _ = deferred.add(bx(1)).unwrap();
                })
                .await;
            drop(view);
        });
        assert_eq!(pos_count(&container), 1);
    }

    #[test]
    #[should_panic(expected = "locking a component view while this thread holds a component view")]
    fn nested_view_panics() {
        let container = container();
        let pos_desc = container.view_descriptor(&[ComponentAccess::immutable::<Pos>()]);
        let vel_desc = container.view_descriptor(&[ComponentAccess::immutable::<Vel>()]);
        let _pos_view = container.lock_view(&pos_desc);
        let _vel_view = container.lock_view(&vel_desc);
    }

    #[test]
    fn views_can_be_taken_again_after_dropping() {
        let container = container();
        let view_desc = container.view_descriptor(&[ComponentAccess::mutable::<Pos>()]);
        drop(container.lock_view(&view_desc));
        drop(container.lock_view(&view_desc));
        container.deferred(|deferred| {
            let _ = deferred.add(bx(1)).unwrap();
        });
    }
}

/// Iterating threads queue removals and replacement adds in deferred scopes
/// around their views, while another thread keeps adding and removing in
/// short scopes. Every object's `Pos` and `Vel` carry the same id, so any
/// mix-up between objects' components would show up as a mismatch. Each
/// object is owned by one thread (`id % THREADS`), which replaces it at most
/// once, so the number of objects stays constant.
#[test]
fn concurrent_deferred_scopes_keep_objects_consistent() {
    const THREADS: u64 = 4;
    const ROUNDS: u64 = 200;
    const OBJECTS: usize = 200;
    const CHURN_IDS: u64 = 1 << 40;

    let container = Arc::new(container());
    container.deferred(|deferred| {
        for id in 0..OBJECTS as u64 {
            let _ = deferred.add(bx(id)).unwrap();
        }
    });

    let stop = Arc::new(AtomicBool::new(false));
    let barrier = Arc::new(Barrier::new(THREADS as usize + 1));

    let iterators: Vec<_> = (0..THREADS)
        .map(|thread_id| {
            let (container, barrier) = (container.clone(), barrier.clone());
            std::thread::spawn(move || {
                let mut replaced = std::collections::HashSet::new();
                let mut next_id = (1 << 20) * THREADS + thread_id;
                let view_desc = container.view_descriptor(&[
                    ComponentAccess::immutable::<Pos>(),
                    ComponentAccess::immutable::<Vel>(),
                ]);
                barrier.wait();
                for round in 0..ROUNDS {
                    container.deferred(|deferred| {
                        let mut view = container.lock_view(&view_desc);
                        for (index, pos, vel) in nalfecs::container_iter!(<Pos, Vel>, &mut view) {
                            assert_eq!(pos.0, vel.0, "components of different objects were paired");

                            let id = pos.0;
                            let owned = id < CHURN_IDS && id % THREADS == thread_id;
                            if owned
                                && (id / THREADS + round).is_multiple_of(17)
                                && replaced.insert(index)
                            {
                                assert!(deferred.remove::<Bx>(index));
                                let _ = deferred.add(bx(next_id)).unwrap();
                                next_id += THREADS;
                            }
                        }
                    });
                }
            })
        })
        .collect();

    let churn = {
        let (container, stop) = (container.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut next_id = CHURN_IDS;
            while !stop.load(Ordering::Relaxed) {
                let index = container.deferred(|deferred| deferred.add(bx(next_id)).unwrap());
                assert_eq!(get_box(&container, index), Some((next_id, next_id)));
                container.deferred(|deferred| assert!(deferred.remove::<Bx>(index)));
                next_id += 1;
            }
        })
    };

    barrier.wait();
    for iterator in iterators {
        iterator.join().expect("iterating thread panicked");
    }
    stop.store(true, Ordering::Relaxed);
    churn.join().expect("churning thread panicked");

    let view_desc = container.view_descriptor(&[
        ComponentAccess::immutable::<Pos>(),
        ComponentAccess::immutable::<Vel>(),
    ]);
    let mut view = container.lock_view(&view_desc);
    let mut count = 0;
    for (_index, pos, vel) in nalfecs::container_iter!(<Pos, Vel>, &mut view) {
        assert_eq!(pos.0, vel.0);
        count += 1;
    }
    assert_eq!(count, OBJECTS);
}

/// Ending a `deferred_async` scope while other threads hold the locks.
mod contended_deferred_async {
    use std::{
        future::Future,
        pin::Pin,
        sync::mpsc,
        task::{Context, Poll, Waker},
        thread::JoinHandle,
        time::Duration,
    };

    use super::*;

    /// Holds a view with `access` on another thread until the returned flag is set.
    fn hold_view_on_another_thread(
        container: &Arc<nalfecs::Container>,
        access: fn() -> ComponentAccess,
    ) -> (Arc<AtomicBool>, JoinHandle<()>) {
        let release = Arc::new(AtomicBool::new(false));
        let held = Arc::new(Barrier::new(2));
        let thread = {
            let (container, release, held) = (container.clone(), release.clone(), held.clone());
            std::thread::spawn(move || {
                let view_desc = container.view_descriptor(&[access()]);
                let view = container.lock_view(&view_desc);
                held.wait();
                while !release.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                drop(view);
            })
        };
        held.wait();
        (release, thread)
    }

    fn release_after(release: &Arc<AtomicBool>, delay: Duration) {
        let release = release.clone();
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            release.store(true, Ordering::Relaxed);
        });
    }

    fn current_thread_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    struct CountPolls<F> {
        inner: Pin<Box<F>>,
        polls: usize,
    }

    impl<F: Future> Future for CountPolls<F> {
        type Output = (F::Output, usize);

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            self.polls += 1;
            let polls = self.polls;
            self.inner.as_mut().poll(cx).map(|output| (output, polls))
        }
    }

    #[test]
    fn sleeps_instead_of_spinning() {
        let container = Arc::new(container());
        let (release, holder) =
            hold_view_on_another_thread(&container, ComponentAccess::mutable::<Pos>);
        release_after(&release, Duration::from_millis(200));

        let ((), polls) = current_thread_runtime().block_on(CountPolls {
            inner: Box::pin(container.deferred_async(async |deferred| {
                let _ = deferred.add(bx(1)).unwrap();
            })),
            polls: 0,
        });
        holder.join().unwrap();

        // Try and yield, retry and hand over, woken once when done. Retrying
        // in a loop would poll thousands of times in 200 ms.
        assert!(polls <= 4, "polled {polls} times");
        assert_eq!(pos_count(&container), 1);
    }

    #[test]
    fn overlapping_views_cannot_starve_it() {
        let container = Arc::new(container());
        let stop = Arc::new(AtomicBool::new(false));

        // Two threads take turns holding a view: one only releases it once
        // the other holds one too, so outside the start there is always a
        // view held. A scope that only ever tries the locks never gets them.
        // A reader that cannot get its view (because a flush is waiting in
        // line) makes the other release after a few milliseconds anyway.
        let holders = Arc::new(AtomicUsize::new(0));
        let readers: Vec<_> = (0..2)
            .map(|_| {
                let (container, stop, holders) = (container.clone(), stop.clone(), holders.clone());
                std::thread::spawn(move || {
                    let view_desc =
                        container.view_descriptor(&[ComponentAccess::immutable::<Pos>()]);
                    while !stop.load(Ordering::Relaxed) {
                        let view = container.lock_view(&view_desc);
                        holders.fetch_add(1, Ordering::SeqCst);
                        let waiting_since = std::time::Instant::now();
                        loop {
                            // Release only while the other reader holds one,
                            // and only one of the two at a time.
                            let handed_over = holders
                                .try_update(Ordering::SeqCst, Ordering::SeqCst, |held| {
                                    (held >= 2).then(|| held - 1)
                                })
                                .is_ok();
                            if handed_over {
                                break;
                            }
                            if stop.load(Ordering::Relaxed)
                                || waiting_since.elapsed() > Duration::from_millis(5)
                            {
                                holders.fetch_sub(1, Ordering::SeqCst);
                                break;
                            }
                            std::thread::yield_now();
                        }
                        drop(view);
                    }
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(20));

        let (done_sender, done) = mpsc::channel();
        let scope = {
            let container = container.clone();
            std::thread::spawn(move || {
                current_thread_runtime().block_on(async {
                    for id in 0..20 {
                        container
                            .deferred_async(async |deferred| {
                                let _ = deferred.add(bx(id)).unwrap();
                            })
                            .await;
                    }
                });
                done_sender.send(()).unwrap();
            })
        };

        let finished = done.recv_timeout(Duration::from_secs(10));
        stop.store(true, Ordering::Relaxed);
        for reader in readers {
            reader.join().unwrap();
        }
        assert!(finished.is_ok(), "the scopes were starved by the views");
        scope.join().unwrap();
        assert_eq!(pos_count(&container), 20);
    }

    #[test]
    fn dropped_while_waiting_is_still_applied() {
        let container = Arc::new(container());
        let (release, holder) =
            hold_view_on_another_thread(&container, ComponentAccess::mutable::<Pos>);

        let mut scope = Box::pin(container.deferred_async(async |deferred| {
            let _ = deferred.add(bx(1)).unwrap();
        }));
        let mut cx = Context::from_waker(Waker::noop());
        // First poll: tries and yields. Second: retries and hands over.
        assert!(scope.as_mut().poll(&mut cx).is_pending());
        assert!(scope.as_mut().poll(&mut cx).is_pending());
        drop(scope);

        release.store(true, Ordering::Relaxed);
        holder.join().unwrap();

        // No other scope ends; the helper thread applies the add.
        for _ in 0..1000 {
            if pos_count(&container) == 1 {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the add was never applied");
    }

    pub struct Fuse;

    impl Drop for Fuse {
        fn drop(&mut self) {
            panic!("fuse blown");
        }
    }

    #[nalfecs::object(container_name = "MineContainer")]
    pub struct Mine {
        fuse: Fuse,
    }

    #[test]
    #[should_panic(
        expected = "applying the operations of a `Container::deferred_async` scope panicked"
    )]
    fn panicking_destructor_is_reported_to_the_task() {
        let container = Arc::new(nalfecs::Container::new([
            Box::new(MineContainer::new()) as Box<dyn nalfecs::ObjectContainer>
        ]));
        let index = container.deferred(|deferred| deferred.add(Mine { fuse: Fuse }).unwrap());

        let (release, _holder) =
            hold_view_on_another_thread(&container, ComponentAccess::immutable::<Fuse>);
        release_after(&release, Duration::from_millis(50));

        current_thread_runtime().block_on(container.deferred_async(async |deferred| {
            assert!(deferred.remove::<Mine>(index));
        }));
    }
}

/// Indices and view descriptors only work with the `Container` that made
/// them (and its clones).
mod separate_containers {
    use super::*;

    /// Two containers with the same layout, each with one box at the same
    /// slot.
    fn two_worlds() -> (
        nalfecs::Container,
        nalfecs::ObjectIndex,
        nalfecs::Container,
        nalfecs::ObjectIndex,
    ) {
        let a = container();
        let b = container();
        let in_a = a.deferred(|deferred| deferred.add(bx(1)).unwrap());
        let in_b = b.deferred(|deferred| deferred.add(bx(2)).unwrap());
        (a, in_a, b, in_b)
    }

    #[test]
    fn removing_with_an_index_of_another_container_does_nothing() {
        let (a, in_a, b, in_b) = two_worlds();

        assert!(!b.deferred(|deferred| deferred.remove::<Bx>(in_a)));
        assert_eq!(get_box(&b, in_b), Some((2, 2)));

        assert!(a.deferred(|deferred| deferred.remove::<Bx>(in_a)));
        assert_eq!(pos_count(&a), 0);
        assert_eq!(pos_count(&b), 1);
    }

    #[test]
    fn getting_with_an_index_of_another_container_finds_nothing() {
        let (_a, in_a, b, _in_b) = two_worlds();

        assert_eq!(get_box(&b, in_a), None);

        let view_desc = b.view_descriptor(&[ComponentAccess::immutable::<Pos>()]);
        let mut view = b.lock_view(&view_desc);
        assert!(nalfecs::container_get!(<Pos>, &mut view, in_a).is_none());
    }

    #[test]
    fn clones_share_indices() {
        let (a, in_a, _b, _in_b) = two_worlds();
        let clone = a.clone();

        assert_eq!(get_box(&clone, in_a), Some((1, 1)));
        assert!(clone.deferred(|deferred| deferred.remove::<Bx>(in_a)));
        assert_eq!(pos_count(&a), 0);
    }

    #[test]
    #[should_panic(expected = "the view descriptor was made by another `Container`")]
    fn locking_with_a_view_descriptor_of_another_container_panics() {
        let (a, _in_a, b, _in_b) = two_worlds();
        let view_desc = a.view_descriptor(&[ComponentAccess::immutable::<Pos>()]);
        let _view = b.lock_view(&view_desc);
    }

    #[test]
    #[should_panic(expected = "the view descriptor was made by another `Container`")]
    fn try_locking_with_a_view_descriptor_of_another_container_panics() {
        let (a, _in_a, b, _in_b) = two_worlds();
        let view_desc = a.view_descriptor(&[ComponentAccess::immutable::<Pos>()]);
        let _view = b.try_lock_view(&view_desc);
    }
}

/// Removing an object moves the last one into its place; indices must keep
/// finding their own object.
#[test]
fn indices_follow_objects_moved_by_removals() {
    let container = container();
    let indices: Vec<_> =
        container.deferred(|deferred| (0..6).map(|id| deferred.add(bx(id)).unwrap()).collect());

    container.deferred(|deferred| {
        assert!(deferred.remove::<Bx>(indices[0]));
        assert!(deferred.remove::<Bx>(indices[3]));
    });
    // Reuses a freed slot, with a newer version.
    let reused = container.deferred(|deferred| deferred.add(bx(100)).unwrap());

    for (id, &index) in indices.iter().enumerate() {
        let expected = (id != 0 && id != 3).then_some((id as u64, id as u64));
        assert_eq!(get_box(&container, index), expected, "object {id}");
    }
    assert_eq!(get_box(&container, reused), Some((100, 100)));

    let view_desc = container.view_descriptor(&[
        ComponentAccess::immutable::<Pos>(),
        ComponentAccess::immutable::<Vel>(),
    ]);
    let mut view = container.lock_view(&view_desc);
    let mut seen: Vec<_> = nalfecs::container_iter!(<Pos, Vel>, &mut view)
        .map(|(index, pos, vel)| {
            assert_eq!(pos.0, vel.0);
            (pos.0, index)
        })
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [
            (1, indices[1]),
            (2, indices[2]),
            (4, indices[4]),
            (5, indices[5]),
            (100, reused)
        ]
    );
}

/// A panicking destructor of a removed component must not keep the other
/// object types' operations of the scope from being applied.
mod panicking_destructor {
    use super::*;

    pub struct Fuse;

    impl Drop for Fuse {
        fn drop(&mut self) {
            panic!("fuse blown");
        }
    }

    #[nalfecs::object(container_name = "MineContainer")]
    pub struct Mine {
        fuse: Fuse,
    }

    #[test]
    fn other_object_types_are_still_applied() {
        // The mines come first, so their panic would stop the boxes' add.
        let container = nalfecs::Container::new([
            Box::new(MineContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
            Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
        ]);
        let mine = container.deferred(|deferred| deferred.add(Mine { fuse: Fuse }).unwrap());

        let scope = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            container.deferred(|deferred| {
                assert!(deferred.remove::<Mine>(mine));
                let _ = deferred.add(bx(1)).unwrap();
            })
        }));

        assert!(scope.is_err(), "the destructor's panic reaches the caller");
        assert_eq!(pos_count(&container), 1);
    }
}
