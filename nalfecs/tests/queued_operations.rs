//! Adding and removing objects: queued with `Container::add_later`,
//! `Container::remove_later` and `ObjectRef::remove_later`, applied by the
//! next access of their object type; `try_lock_view`, `apply_pending` and
//! `try_apply_pending`; indices.

use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use nalfecs::{ComponentList, ObjectIndex, WouldBlock};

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

fn tag_count(container: &nalfecs::Container) -> usize {
    container.component_iter::<Tag, _>(|iter| iter.count())
}

fn get_box(container: &nalfecs::Container, index: ObjectIndex) -> Option<(u64, u64)> {
    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos, Vel>));
    let mut view = container.lock_view_for_object(&view_desc, index);
    nalfecs::container_get!(<Pos, Vel>, &mut view, index).map(|(pos, vel)| (pos.0, vel.0))
}

#[test]
fn adds_are_applied_by_the_next_access() {
    let container = container();
    let index = container.add_later(bx(7)).unwrap();
    assert_eq!(container.pending_operations::<Bx>().unwrap(), 1);

    assert_eq!(get_box(&container, index), Some((7, 7)));
    assert_eq!(container.pending_operations::<Bx>().unwrap(), 0);
    assert_eq!(pos_count(&container), 1);
}

#[test]
fn indices_stay_distinct_across_slot_reuse() {
    let container = container();
    let mut expected = Vec::new();

    for round in 0..10u64 {
        for id in round * 5..round * 5 + 5 {
            expected.push((container.add_later(bx(id)).unwrap(), id));
        }
        // Free some slots so later rounds reuse them.
        if round % 2 == 1 {
            let (index, _) = expected.remove(0);
            container.remove_later(index);
        }
        container.apply_pending();
    }

    assert_eq!(pos_count(&container), expected.len());
    for (index, id) in expected {
        assert_eq!(get_box(&container, index), Some((id, id)));
    }
}

#[test]
fn queuing_while_iterating() {
    let container = container();
    let indices: Vec<_> = (0..10)
        .map(|id| container.add_later(bx(id)).unwrap())
        .collect();

    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos, Vel>));
    let mut view = container.lock_view(&view_desc);
    for (index, pos, vel) in nalfecs::container_iter!(<Pos, Vel>, &mut view) {
        vel.update_later(|vel| vel.0 += 100);
        if pos.0.is_multiple_of(2) {
            index.remove_later();
        } else {
            container.add_later(bx(pos.0 + 1000)).unwrap();
        }
    }
    drop(view);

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
fn removing_an_object_whose_add_is_queued() {
    let container = container();
    let index = container.add_later(bx(3)).unwrap();
    container.remove_later(index);
    assert_eq!(pos_count(&container), 0);
    assert_eq!(get_box(&container, index), None);
}

#[test]
fn removing_twice_removes_once() {
    let container = container();
    let index = container.add_later(bx(3)).unwrap();
    let other = container.add_later(bx(4)).unwrap();
    container.apply_pending();

    container.remove_later(index);
    container.remove_later(index);

    assert_eq!(pos_count(&container), 1);
    assert_eq!(get_box(&container, other), Some((4, 4)));
}

#[test]
fn removing_a_stale_index_does_nothing() {
    let container = container();
    let index = container.add_later(bx(1)).unwrap();
    container.remove_later(index);
    let ball = container.add_later(ball(2)).unwrap();
    container.apply_pending();

    container.remove_later(index);
    assert_eq!(pos_count(&container), 1, "the ball is still there");
    // Even if a new object reuses its slot.
    let reused = container.add_later(bx(3)).unwrap();
    container.apply_pending();
    container.remove_later(index);
    assert_eq!(pos_count(&container), 2);

    // An index needs no type: it knows its object type.
    container.remove_later(ball);
    container.remove_later(reused);
    assert_eq!(pos_count(&container), 0);
}

/// Adding an object whose type the container does not store fails, and
/// gives the object back.
#[test]
fn adding_an_object_type_the_container_does_not_store_fails() {
    #[derive(Debug, PartialEq)]
    pub struct Label(pub &'static str);

    #[nalfecs::object(container_name = "SignContainer")]
    pub struct Sign {
        label: Label,
    }

    let container = container();
    let error = container
        .add_later(Sign {
            label: Label("exit"),
        })
        .unwrap_err();
    assert!(
        error.to_string().contains("Sign"),
        "names the type: {error}"
    );
    assert!(format!("{error:?}").contains("Sign"));
    // The cause, which is also the error's source.
    let cause = error.cause();
    assert!(cause.to_string().contains("no object container"));
    let source = std::error::Error::source(&error).expect("has a source");
    assert_eq!(source.to_string(), cause.to_string());
    assert_eq!(error.object().label, Label("exit"));
    assert_eq!(error.into_object().label, Label("exit"));
    assert_eq!(container.pending_operations::<Bx>().unwrap(), 0);

    // Counting its pending operations fails with the same cause.
    assert_eq!(container.pending_operations::<Sign>(), Err(cause));
}

/// While a view holds both object types, operations queue up; once it is
/// dropped, they are applied in the order they were queued.
#[test]
fn operations_queued_while_a_view_is_held_are_applied_in_order() {
    let container = container();
    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    let view = container.lock_view(&view_desc);

    container.add_later(ball(10)).unwrap();
    let first = container.add_later(bx(1)).unwrap();
    let second = container.add_later(bx(2)).unwrap();
    container.remove_later(first);
    container.add_later(ball(11)).unwrap();
    assert!(matches!(container.try_apply_pending(), Err(WouldBlock)));
    drop(view);

    assert_eq!(get_box(&container, first), None);
    assert_eq!(get_box(&container, second), Some((2, 2)));
    assert_eq!(pos_count(&container), 3);
    assert_eq!(tag_count(&container), 2);
}

/// A view does not start while operations of its object types are queued:
/// a try fails if it cannot apply them.
#[test]
fn try_lock_view_fails_while_operations_it_must_apply_are_blocked() {
    let container = container();
    container.add_later(bx(1)).unwrap();
    container.apply_pending();

    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    let held = container.lock_view(&positions);
    // Another view of the same components is fine.
    assert!(container.try_lock_view(&positions).is_ok());
    container.add_later(bx(2)).unwrap();
    // Now it has to apply the add first, which the held view blocks.
    assert!(matches!(
        container.try_lock_view(&positions),
        Err(WouldBlock)
    ));
    drop(held);
    let mut view = container.try_lock_view(&positions).unwrap();
    assert_eq!(nalfecs::container_iter!(<Pos>, &mut view).count(), 2);
}

#[test]
fn try_lock_view_fails_instead_of_waiting_for_a_writer() {
    let container = container();
    container.add_later(bx(1)).unwrap();

    let writing = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos>));
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    let velocities = container.view_descriptor(nalfecs::type_descriptors!(<Vel>));
    container.write(&writing, |_| {
        assert!(matches!(
            container.try_lock_view(&positions),
            Err(WouldBlock)
        ));
        // A view of other components does not conflict.
        assert!(container.try_lock_view(&velocities).is_ok());
    });
    assert!(container.try_lock_view(&positions).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adding_and_removing_from_spawned_tasks() {
    let container = Arc::new(container());

    let tasks: Vec<_> = (0..4)
        .map(|task_id| {
            let container = container.clone();
            tokio::spawn(async move {
                let mut indices = Vec::new();
                for id in 0..25 {
                    indices.push(container.add_later(bx(task_id * 100 + id)).unwrap());
                    tokio::task::yield_now().await;
                }
                indices
            })
        })
        .collect();

    let mut indices = Vec::new();
    for task in tasks {
        indices.extend(task.await.unwrap());
    }
    assert_eq!(pos_count(&container), 100);

    for index in indices {
        container.remove_later(index);
    }
    assert_eq!(pos_count(&container), 0);
}

mod deadlock_detection {
    use super::*;

    /// Queuing never waits, so it works while the thread holds a view, even
    /// one blocking the operations. They are applied once the view is
    /// dropped.
    #[test]
    fn queuing_while_holding_a_blocking_view() {
        let container = container();
        let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
        let view = container.lock_view(&view_desc);
        container.add_later(bx(1)).unwrap();
        assert!(matches!(container.try_apply_pending(), Err(WouldBlock)));
        drop(view);
        assert_eq!(pos_count(&container), 1);
    }

    #[test]
    #[should_panic(
        expected = "applying the pending operations while this thread holds a component view"
    )]
    fn apply_pending_while_holding_a_view_panics() {
        let container = container();
        let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Tag>));
        let _view = container.lock_view(&view_desc);
        container.apply_pending();
    }

    #[test]
    #[should_panic(expected = "locking a component view while this thread holds a component view")]
    fn nested_view_panics() {
        let container = container();
        let pos_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
        let vel_desc = container.view_descriptor(nalfecs::type_descriptors!(<Vel>));
        let _pos_view = container.lock_view(&pos_desc);
        let _vel_view = container.lock_view(&vel_desc);
    }

    #[test]
    #[should_panic(expected = "locking a component view while this thread holds a component view")]
    fn writing_while_holding_a_view_panics() {
        let container = container();
        let pos_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
        let vel_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Vel>));
        let _pos_view = container.lock_view(&pos_desc);
        container.write(&vel_desc, |_| {});
    }

    #[test]
    fn views_can_be_taken_again_after_dropping() {
        let container = container();
        let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
        drop(container.lock_view(&view_desc));
        drop(container.lock_view(&view_desc));
        container.add_later(bx(1)).unwrap();
        assert_eq!(pos_count(&container), 1);
    }
}

/// Iterating threads queue removals and replacement adds while they iterate,
/// while another thread keeps adding and removing. Every object's `Pos` and
/// `Vel` carry the same id, so any mix-up between objects' components would
/// show up as a mismatch. Each object is owned by one thread
/// (`id % THREADS`), which replaces it at most once, so the number of
/// objects stays constant.
#[test]
fn concurrent_queuing_keeps_objects_consistent() {
    const THREADS: u64 = 4;
    const ROUNDS: u64 = 200;
    const OBJECTS: usize = 200;
    const CHURN_IDS: u64 = 1 << 40;

    let container = Arc::new(container());
    for id in 0..OBJECTS as u64 {
        container.add_later(bx(id)).unwrap();
    }

    let stop = Arc::new(AtomicBool::new(false));
    let barrier = Arc::new(Barrier::new(THREADS as usize + 1));

    let iterators: Vec<_> = (0..THREADS)
        .map(|thread_id| {
            let (container, barrier) = (container.clone(), barrier.clone());
            std::thread::spawn(move || {
                let mut replaced = std::collections::HashSet::new();
                let mut next_id = (1 << 20) * THREADS + thread_id;
                let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos, Vel>));
                barrier.wait();
                for round in 0..ROUNDS {
                    for (object, pos, vel) in
                        nalfecs::container_iter!(<Pos, Vel>, view_desc, container)
                    {
                        assert_eq!(pos.0, vel.0, "components of different objects were paired");

                        let id = pos.0;
                        let owned = id < CHURN_IDS && id % THREADS == thread_id;
                        if owned
                            && (id / THREADS + round).is_multiple_of(17)
                            && replaced.insert(object.index())
                        {
                            object.remove_later();
                            container.add_later(bx(next_id)).unwrap();
                            next_id += THREADS;
                        }
                    }
                }
            })
        })
        .collect();

    let churn = {
        let (container, stop) = (container.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut next_id = CHURN_IDS;
            while !stop.load(Ordering::Relaxed) {
                let index = container.add_later(bx(next_id)).unwrap();
                // Locking the view applied the add.
                assert_eq!(get_box(&container, index), Some((next_id, next_id)));
                container.remove_later(index);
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

    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos, Vel>));
    let mut count = 0;
    for (_object, pos, vel) in nalfecs::container_iter!(<Pos, Vel>, view_desc, container) {
        assert_eq!(pos.0, vel.0);
        count += 1;
    }
    assert_eq!(count, OBJECTS);
}

/// Queuing while other threads hold the locks.
mod contended {
    use std::{sync::mpsc, thread::JoinHandle, time::Duration};

    use super::*;

    /// Holds a view of `components` on another thread until the returned
    /// flag is set.
    fn hold_view_on_another_thread<L: nalfecs::ReadOnlyAccessList>(
        container: &Arc<nalfecs::Container>,
        components: ComponentList<L>,
    ) -> (Arc<AtomicBool>, JoinHandle<()>) {
        let release = Arc::new(AtomicBool::new(false));
        let held = Arc::new(Barrier::new(2));
        let thread = {
            let (container, release, held) = (container.clone(), release.clone(), held.clone());
            std::thread::spawn(move || {
                let view_desc = container.view_descriptor(components);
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

    #[test]
    fn queuing_never_waits_and_the_next_access_applies() {
        let container = Arc::new(container());
        let (release, holder) =
            hold_view_on_another_thread(&container, nalfecs::type_descriptors!(<Pos>));

        let index = container.add_later(bx(1)).unwrap();
        container.add_later(bx(2)).unwrap();
        assert!(matches!(container.try_apply_pending(), Err(WouldBlock)));

        release.store(true, Ordering::Relaxed);
        holder.join().unwrap();

        assert_eq!(get_box(&container, index), Some((1, 1)));
        assert_eq!(pos_count(&container), 2);
    }

    #[test]
    fn apply_pending_cannot_be_starved_by_overlapping_views() {
        let container = Arc::new(container());
        let stop = Arc::new(AtomicBool::new(false));

        // Two threads take turns holding a view: one only releases it once
        // the other holds one too, so outside the start there is always a
        // view held, and every try fails. A reader that cannot get its view
        // (because `apply_pending` is waiting in line) makes the other release
        // after a few milliseconds anyway.
        let holders = Arc::new(AtomicUsize::new(0));
        let readers: Vec<_> = (0..2)
            .map(|_| {
                let (container, stop, holders) = (container.clone(), stop.clone(), holders.clone());
                std::thread::spawn(move || {
                    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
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
        let applier = {
            let container = container.clone();
            std::thread::spawn(move || {
                for id in 0..20 {
                    container.add_later(bx(id)).unwrap();
                }
                container.apply_pending();
                done_sender.send(()).unwrap();
            })
        };

        let finished = done.recv_timeout(Duration::from_secs(10));
        stop.store(true, Ordering::Relaxed);
        for reader in readers {
            reader.join().unwrap();
        }
        assert!(finished.is_ok(), "`apply_pending` was starved by the views");
        applier.join().unwrap();
        assert_eq!(pos_count(&container), 20);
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

    /// The destructor runs in the access that applies the removal, not in
    /// the call that queued it.
    #[test]
    fn panicking_destructor_panics_in_the_access_applying_it() {
        let container = Arc::new(nalfecs::Container::new([
            Box::new(MineContainer::new()) as Box<dyn nalfecs::ObjectContainer>
        ]));
        let index = container.add_later(Mine { fuse: Fuse }).unwrap();
        container.apply_pending();

        let (release, holder) =
            hold_view_on_another_thread(&container, nalfecs::type_descriptors!(<Fuse>));
        container.remove_later(index);
        release.store(true, Ordering::Relaxed);
        // The holder's view, when dropped, tries to apply the removal, so the
        // destructor may panic there, or else in the next access, here.
        let held = holder.join();
        let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            container.try_apply_pending()
        }));
        // Whichever access applied it panicked.
        assert!(
            held.is_err() || applied.is_err(),
            "the destructor's panic reaches the access applying it"
        );
        assert_eq!(
            container.component_iter::<Fuse, _>(|fuses| fuses.count()),
            0
        );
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
        ObjectIndex,
        nalfecs::Container,
        ObjectIndex,
    ) {
        let a = container();
        let b = container();
        let in_a = a.add_later(bx(1)).unwrap();
        let in_b = b.add_later(bx(2)).unwrap();
        (a, in_a, b, in_b)
    }

    #[test]
    fn removing_with_an_index_of_another_container_does_nothing() {
        let (a, in_a, b, in_b) = two_worlds();

        b.remove_later(in_a);
        assert_eq!(get_box(&b, in_b), Some((2, 2)));

        a.remove_later(in_a);
        assert_eq!(pos_count(&a), 0);
        assert_eq!(pos_count(&b), 1);
    }

    #[test]
    fn getting_with_an_index_of_another_container_finds_nothing() {
        let (_a, in_a, b, _in_b) = two_worlds();

        assert_eq!(get_box(&b, in_a), None);

        let view_desc = b.view_descriptor(nalfecs::type_descriptors!(<Pos>));
        let mut view = b.lock_view(&view_desc);
        assert!(nalfecs::container_get!(<Pos>, &mut view, in_a).is_none());
    }

    #[test]
    fn clones_share_indices() {
        let (a, in_a, _b, _in_b) = two_worlds();
        let clone = a.clone();

        assert_eq!(get_box(&clone, in_a), Some((1, 1)));
        clone.remove_later(in_a);
        assert_eq!(pos_count(&a), 0);
    }

    /// A view descriptor made by another container works too: here one
    /// whose object types are in another order, so the positions differ.
    #[test]
    fn a_view_descriptor_of_another_container_works() {
        let a = container();
        let reversed = nalfecs::Container::new([
            Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
            Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
        ]);
        let in_reversed = reversed.add_later(ball(7)).unwrap();
        reversed.add_later(bx(8)).unwrap();
        let balls = a.view_descriptor(nalfecs::type_descriptors!(<Pos, Tag>));
        let removals =
            reversed.subscribe_to_removals(&a.view_descriptor(nalfecs::type_descriptors!(<Tag>)));

        let mut view = reversed.lock_view(&balls);
        let found: Vec<_> = nalfecs::container_iter!(<Pos, Tag>, &mut view)
            .map(|(object, pos, tag)| (object.index(), pos.0, tag.0))
            .collect();
        assert_eq!(found, [(in_reversed, 7, 7)]);
        drop(view);

        let mut view = reversed.try_lock_view(&balls).unwrap();
        assert_eq!(nalfecs::container_iter!(<Pos, Tag>, &mut view).count(), 1);
        drop(view);
        let mut view = reversed.lock_view_for_object(&balls, in_reversed);
        assert!(nalfecs::container_get!(<Pos, Tag>, &mut view, in_reversed).is_some());
        drop(view);

        reversed.remove_later(in_reversed);
        reversed.apply_pending();
        assert_eq!(
            removals
                .drain()
                .map(|removed| removed.index())
                .collect::<Vec<_>>(),
            [in_reversed]
        );
    }
}

/// Removing an object moves the last one into its place; indices must keep
/// finding their own object.
#[test]
fn indices_follow_objects_moved_by_removals() {
    let container = container();
    let indices: Vec<_> = (0..6)
        .map(|id| container.add_later(bx(id)).unwrap())
        .collect();
    container.apply_pending();

    container.remove_later(indices[0]);
    container.remove_later(indices[3]);
    container.apply_pending();
    // Reuses a freed slot, with a newer version.
    let reused = container.add_later(bx(100)).unwrap();

    for (id, &index) in indices.iter().enumerate() {
        let expected = (id != 0 && id != 3).then_some((id as u64, id as u64));
        assert_eq!(get_box(&container, index), expected, "object {id}");
    }
    assert_eq!(get_box(&container, reused), Some((100, 100)));

    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos, Vel>));
    let mut seen: Vec<_> = nalfecs::container_iter!(<Pos, Vel>, view_desc, container)
        .map(|(object, pos, vel)| {
            assert_eq!(pos.0, vel.0);
            (pos.0, object.index())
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
/// object types' operations from being applied.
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

    /// The removal is applied by `apply_pending`, whose panic reaches the
    /// caller once the other object types' operations are applied.
    #[test]
    fn other_object_types_are_still_applied() {
        let container = nalfecs::Container::new([
            Box::new(MineContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
            Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
        ]);
        let mine = container.add_later(Mine { fuse: Fuse }).unwrap();
        container.apply_pending();
        // Without subscribers, queued for the next access.
        container.remove_later(mine);
        container.add_later(bx(1)).unwrap();

        let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            container.apply_pending();
        }));

        assert!(
            applied.is_err(),
            "the destructor's panic reaches the caller"
        );
        assert_eq!(container.pending_operations::<Mine>().unwrap(), 0);
        assert_eq!(pos_count(&container), 1);
    }
}

/// Queued operations are counted per object type, until they are applied.
#[test]
fn pending_operations_are_counted_per_object_type() {
    #[nalfecs::object(container_name = "UnstoredContainer")]
    pub struct Unstored {
        pos: Pos,
    }

    let container = container();
    assert_eq!(container.pending_operations::<Bx>().unwrap(), 0);
    assert!(container.pending_operations::<Unstored>().is_err());

    let boxes = container.view_descriptor(nalfecs::type_descriptors!(<Vel>));
    let view = container.lock_view(&boxes);
    let added = container.add_later(bx(1)).unwrap();
    container.add_later(bx(2)).unwrap();
    container.remove_later(added);
    container.add_later(ball(3)).unwrap();
    assert_eq!(container.pending_operations::<Bx>().unwrap(), 3);
    assert_eq!(container.pending_operations::<Ball>().unwrap(), 1);

    drop(view);
    container.apply_pending();
    assert_eq!(container.pending_operations::<Bx>().unwrap(), 0);
    assert_eq!(container.pending_operations::<Ball>().unwrap(), 0);
    assert_eq!(pos_count(&container), 2);
}

/// Locking a view applies the operations queued on its object types before
/// it takes any lock: the destructors of removed components then run while
/// the thread holds nothing, so they can use the container too.
mod destructors_run_before_the_view_is_locked {
    use std::sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    use std::time::Duration;

    use nalfecs::Container;

    pub struct A(pub u32);

    static CONTAINER: OnceLock<Container> = OnceLock::new();
    static DROPS: AtomicUsize = AtomicUsize::new(0);

    /// Writes every `A` when dropped.
    pub struct WritesOnDrop;

    impl Drop for WritesOnDrop {
        fn drop(&mut self) {
            if let Some(container) = CONTAINER.get() {
                container.component_iter_mut::<A, _>(|a| a.for_each(|a| a.0 += 1));
                DROPS.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    #[nalfecs::object]
    pub struct Plain {
        a: A,
    }

    #[nalfecs::object]
    pub struct Noisy {
        a: A,
        writes_on_drop: WritesOnDrop,
    }

    #[test]
    fn a_destructor_can_lock_while_a_view_is_being_locked() {
        let container =
            CONTAINER.get_or_init(|| Container::builder().with::<Plain>().with::<Noisy>().build());
        container.add_later(Plain { a: A(0) }).unwrap();
        let noisy = container
            .add_later(Noisy {
                a: A(0),
                writes_on_drop: WritesOnDrop,
            })
            .unwrap();
        container.apply_pending();
        let desc = container.view_descriptor(nalfecs::type_descriptors!(<A>));

        // Runs on another thread, so that a deadlock fails the test instead
        // of hanging it.
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            container.remove_later(noisy);
            // Applies it: the destructor writes every `A`, which the view
            // locks too.
            let total: u32 = nalfecs::container_iter!(<A>, desc, container)
                .map(|(_, a)| a.0)
                .sum();
            let _ = done.send(total);
        });
        let total = finished
            .recv_timeout(Duration::from_secs(10))
            .expect("locking the view finished (no self-deadlock)");
        assert_eq!(DROPS.load(Ordering::SeqCst), 1);
        assert_eq!(total, 1, "the view sees the destructor's write");
    }
}
