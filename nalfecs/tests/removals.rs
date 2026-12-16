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
        self.container
            .add_later(Ball {
                pos: Pos(pos),
                vel: Vel(pos * 10),
                counted,
            })
            .unwrap()
    }

    fn add_wall(&self, pos: i32) -> ObjectIndex {
        self.container.add_later(Wall { pos: Pos(pos) }).unwrap()
    }

    fn remove_ball(&self, index: ObjectIndex) {
        self.container.remove_later(index);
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
    world.container.remove_later(wall);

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

    world.container.remove_later(wall);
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

/// Without subscribers, a removal waits for the next access of its object
/// type, which applies it before it could see the object, and drops it.
#[test]
fn without_subscribers_the_object_is_dropped_by_the_next_access() {
    let world = World::new();
    let ball = world.add_ball(1);
    world.container.apply_pending();
    world.remove_ball(ball);
    assert_eq!(world.drops(), 0, "not applied yet");
    let positions = world
        .container
        .component_iter::<Pos, _>(|positions| positions.count());
    assert_eq!(positions, 0);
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

/// An object added and removed before any access is stored by one batch,
/// and removed by it: it is received, though no view saw it.
#[test]
fn objects_added_and_removed_in_one_batch_are_received() {
    let world = World::new();
    let removals = world
        .container
        .subscribe_to_removals(&world.container.view_descriptor(type_descriptors!(<Pos>)));

    let ball = world.add_ball(1);
    world.remove_ball(ball);

    let removed: Vec<_> = removals.drain().map(|removed| removed.index()).collect();
    assert_eq!(removed, [ball]);
    assert_eq!(world.drops(), 1);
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

/// A batch whose replaced value panics when dropped: the batch's removals
/// still reach the subscribers, and the panic reaches the access applying it.
#[test]
fn a_panicking_destructor_does_not_keep_subscribers_from_the_batch() {
    let container = Container::new([Box::new(MineContainer::new()) as Box<dyn ObjectContainer>]);
    let armed = container
        .add_later(Mine {
            pos: Pos(1),
            fuse: Fuse(true),
        })
        .unwrap();
    let defused = container
        .add_later(Mine {
            pos: Pos(2),
            fuse: Fuse(false),
        })
        .unwrap();
    let removals =
        container.subscribe_to_removals(&container.view_descriptor(type_descriptors!(<Pos>)));

    let fuses = container.view_descriptor(type_descriptors!(<Fuse>));
    let batch = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut view = container.lock_view(&fuses);
        for (mine, fuse) in nalfecs::container_iter!(<Fuse>, &mut view) {
            if mine == armed {
                // Replaces the armed fuse, which blows when dropped.
                fuse.set_later(Fuse(false));
            } else {
                mine.remove_later();
            }
        }
    }));
    assert!(batch.is_err(), "the armed fuse's destructor panicked");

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
    world.container.remove_later(wall);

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
