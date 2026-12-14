//! Subscriptions to removed objects: every subscriber receives every object
//! removed from the object types its read-only view descriptor covers, and
//! the object is dropped once all of them dropped it.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use nalfecs::{Container, ObjectContainer, ObjectIndex, type_descriptors};

#[derive(Debug, PartialEq)]
pub struct Pos(pub i32);
#[derive(Debug, PartialEq)]
pub struct Vel(pub i32);

/// Counts how many times it was dropped.
pub struct Counted(pub Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    pos: Pos,
    vel: Vel,
    counted: Counted,
}

/// Has no `Vel`.
#[nalfecs::object(container_name = "WallContainer")]
pub struct Wall {
    pos: Pos,
}

struct World {
    container: Container,
    drops: Arc<AtomicUsize>,
}

impl World {
    fn new() -> Self {
        Self {
            container: Container::new([
                Box::new(BallContainer::new()) as Box<dyn ObjectContainer>,
                Box::new(WallContainer::new()) as Box<dyn ObjectContainer>,
            ]),
            drops: Arc::default(),
        }
    }

    fn add_ball(&self, pos: i32) -> ObjectIndex {
        let counted = Counted(self.drops.clone());
        self.container.deferred(|deferred| {
            deferred
                .add(Ball {
                    pos: Pos(pos),
                    vel: Vel(pos * 10),
                    counted,
                })
                .unwrap()
        })
    }

    fn add_wall(&self, pos: i32) -> ObjectIndex {
        self.container
            .deferred(|deferred| deferred.add(Wall { pos: Pos(pos) }).unwrap())
    }

    fn remove_ball(&self, index: ObjectIndex) {
        self.container
            .deferred(|deferred| assert!(deferred.remove::<Ball>(index)));
    }

    fn drops(&self) -> usize {
        self.drops.load(Ordering::SeqCst)
    }
}

#[test]
fn receives_the_objects_removed_from_the_covered_object_types() {
    let world = World::new();
    let ball = world.add_ball(1);
    let wall = world.add_wall(2);
    let removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Pos>)));

    world.remove_ball(ball);
    world
        .container
        .deferred(|deferred| assert!(deferred.remove::<Wall>(wall)));

    let removed: Vec<_> = removals.drain().collect();
    assert_eq!(removed.len(), 2);
    assert_eq!(removed[0].index(), ball);
    assert_eq!(removed[0].component::<Pos>(), Some(&Pos(1)));
    assert_eq!(removed[0].component::<Vel>(), Some(&Vel(10)));
    assert_eq!(removed[1].index(), wall);
    assert_eq!(removed[1].component::<Pos>(), Some(&Pos(2)));
    // Walls have no `Vel`.
    assert_eq!(removed[1].component::<Vel>(), None);

    assert_eq!(removals.drain().count(), 0);
}

#[test]
fn object_types_the_view_descriptor_does_not_cover_are_not_received() {
    let world = World::new();
    let wall = world.add_wall(2);
    let ball = world.add_ball(1);
    // Only balls have `Vel`.
    let removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Vel>)));

    world
        .container
        .deferred(|deferred| assert!(deferred.remove::<Wall>(wall)));
    world.remove_ball(ball);

    let removed: Vec<_> = removals.drain().map(|removed| removed.index()).collect();
    assert_eq!(removed, [ball]);
}

#[test]
fn the_object_is_dropped_once_every_subscriber_dropped_it() {
    let world = World::new();
    let ball = world.add_ball(1);
    let desc = world.container.view_descriptor(type_descriptors!(<Pos>));
    let first = world.container.subscribe_to_removals(&desc);
    let second = world.container.subscribe_to_removals(&desc);

    world.remove_ball(ball);
    assert_eq!(world.drops(), 0, "both subscribers still hold it");

    drop(first.drain().collect::<Vec<_>>());
    assert_eq!(world.drops(), 0, "the second one still holds it");

    drop(second.drain().collect::<Vec<_>>());
    assert_eq!(world.drops(), 1);
}

#[test]
fn without_subscribers_the_object_is_dropped_right_away() {
    let world = World::new();
    let ball = world.add_ball(1);
    world.remove_ball(ball);
    assert_eq!(world.drops(), 1);
}

#[test]
fn dropping_the_receiver_ends_the_subscription() {
    let world = World::new();
    let ball = world.add_ball(1);
    let removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Pos>)));
    drop(removals);

    world.remove_ball(ball);
    assert_eq!(world.drops(), 1);
}

#[test]
fn objects_removed_before_their_add_was_applied_are_not_received() {
    let world = World::new();
    let removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Pos>)));

    // The inner scope ends first: its removal is applied before the outer
    // scope's add, so no view ever sees the ball.
    let counted = Counted(world.drops.clone());
    world.container.deferred(|outer| {
        let ball = outer
            .add(Ball {
                pos: Pos(1),
                vel: Vel(1),
                counted,
            })
            .unwrap();
        world
            .container
            .deferred(|inner| assert!(inner.remove::<Ball>(ball)));
    });

    assert_eq!(removals.drain().count(), 0);
    assert_eq!(world.drops(), 1);
}

#[test]
#[should_panic(expected = "subscriptions to removals take a read-only view descriptor")]
fn a_view_descriptor_that_writes_panics() {
    let world = World::new();
    let _ = world.container.subscribe_to_removals(
        &world
            .container
            .view_descriptor(type_descriptors!(<mut Pos>)),
    );
}

#[test]
fn recv_waits_for_the_next_removal() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let world = Arc::new(World::new());
    let ball = world.add_ball(1);
    let mut removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Pos>)));

    let removed = runtime.block_on(async {
        let remover = {
            let world = world.clone();
            tokio::spawn(async move {
                tokio::task::yield_now().await;
                world.remove_ball(ball);
            })
        };
        let removed = removals.recv().await.unwrap();
        remover.await.unwrap();
        removed
    });
    assert_eq!(removed.index(), ball);
    assert_eq!(removed.component::<Pos>(), Some(&Pos(1)));
}

#[test]
fn recv_ends_once_the_container_is_gone() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let world = World::new();
    let ball = world.add_ball(1);
    let mut removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Pos>)));
    world.remove_ball(ball);
    drop(world);

    runtime.block_on(async {
        // What was removed before is still received, then nothing more.
        assert!(removals.recv().await.is_some());
        assert!(removals.recv().await.is_none());
    });
}

#[test]
fn removals_on_another_thread_wake_the_receiver() {
    const BALLS: usize = 500;
    let world = Arc::new(World::new());
    let balls: Vec<ObjectIndex> = (0..BALLS).map(|i| world.add_ball(i as i32)).collect();
    let mut removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Pos>)));

    let remover = {
        let world = world.clone();
        std::thread::spawn(move || {
            for ball in balls {
                world.remove_ball(ball);
            }
        })
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .build()
        .unwrap();
    let mut received = runtime.block_on(async {
        let mut received = Vec::new();
        while received.len() < BALLS {
            let removed = removals.recv().await.unwrap();
            received.push(removed.component::<Pos>().unwrap().0);
        }
        received
    });
    remover.join().unwrap();

    received.sort();
    assert_eq!(received, (0..BALLS as i32).collect::<Vec<_>>());
    assert_eq!(world.drops(), BALLS, "every received object was dropped");
}

/// Panics when dropped, if armed.
pub struct Fuse(pub bool);

impl Drop for Fuse {
    fn drop(&mut self) {
        if self.0 && !std::thread::panicking() {
            panic!("fuse blown");
        }
    }
}

#[nalfecs::object(container_name = "MineContainer")]
pub struct Mine {
    pos: Pos,
    fuse: Fuse,
}

/// A batch where an object that was never visible panics when dropped: the
/// batch's visible removals still reach the subscribers.
#[test]
fn a_panicking_destructor_does_not_keep_subscribers_from_the_batch() {
    let container = Container::new([Box::new(MineContainer::new()) as Box<dyn ObjectContainer>]);
    let defused = container.deferred(|deferred| {
        deferred
            .add(Mine {
                pos: Pos(1),
                fuse: Fuse(false),
            })
            .unwrap()
    });
    let removals =
        container.subscribe_to_removals(&container.view_descriptor(type_descriptors!(<Pos>)));

    // The inner scope removes the armed mine before its add is applied, so
    // the outer scope's batch drops it unseen, and removes the defused one.
    let scope = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        container.deferred(|outer| {
            let armed = outer
                .add(Mine {
                    pos: Pos(2),
                    fuse: Fuse(true),
                })
                .unwrap();
            container.deferred(|inner| assert!(inner.remove::<Mine>(armed)));
            assert!(outer.remove::<Mine>(defused));
        })
    }));
    assert!(scope.is_err(), "the armed mine's destructor panicked");

    let removed: Vec<_> = removals.drain().map(|removed| removed.index()).collect();
    assert_eq!(removed, [defused]);
}

/// A subscription covering no object type can never receive anything, so
/// `recv` does not wait.
#[test]
fn recv_ends_at_once_without_covered_object_types() {
    pub struct Unused;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let world = World::new();
    let mut removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Unused>)));
    runtime.block_on(async {
        assert!(removals.recv().await.is_none());
    });
}

/// `removed_iter!` reads removed objects like a view: in removal order, only
/// the objects that have every non-optional component, with `None` for a
/// missing optional one.
#[test]
fn removed_objects_are_iterated_like_a_view() {
    let world = World::new();
    let ball = world.add_ball(1);
    let wall = world.add_wall(2);
    let removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Pos>)));
    world.remove_ball(ball);
    world
        .container
        .deferred(|deferred| assert!(deferred.remove::<Wall>(wall)));

    let removed = removals.drain();
    let all: Vec<_> = nalfecs::removed_iter!(<Pos, ?Vel>, &removed)
        .map(|(index, pos, vel)| (index, pos.0, vel.map(|vel| vel.0)))
        .collect();
    assert_eq!(all, [(ball, 1, Some(10)), (wall, 2, None)]);

    let with_vel: Vec<_> = nalfecs::removed_iter!(<Vel, Pos,>, &removed)
        .map(|(index, vel, pos)| (index, vel.0, pos.0))
        .collect();
    assert_eq!(with_vel, [(ball, 10, 1)]);

    // Still holds them, so they are dropped only with the batch.
    assert_eq!(removed.len(), 2);
    assert_eq!(world.drops(), 0);
    drop(removed);
    assert_eq!(world.drops(), 1);
}

/// The batch can also be consumed by value, as before.
#[test]
fn a_drained_batch_hands_out_its_objects_by_value() {
    let world = World::new();
    let balls = [world.add_ball(1), world.add_ball(2), world.add_ball(3)];
    let removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Vel>)));
    for ball in balls {
        world.remove_ball(ball);
    }

    let mut removed = removals.drain();
    assert_eq!(removed.len(), 3);
    let first = removed.next().unwrap();
    assert_eq!(first.index(), balls[0]);
    // Iterating by reference sees what is left.
    assert_eq!(nalfecs::removed_iter!(<Pos>, &removed).count(), 2);
    let last = removed.next_back().unwrap();
    assert_eq!(last.index(), balls[2]);
    assert_eq!(
        removed.map(|removed| removed.index()).collect::<Vec<_>>(),
        [balls[1]]
    );
}
