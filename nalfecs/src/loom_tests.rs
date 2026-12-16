//! Model checks of the protocols that coordinate threads through atomics
//! and short-lived mutexes (see [`crate::sync`]): loom runs each test under
//! every interleaving of its threads, and every outcome the memory model
//! allows.
//!
//! Run them with:
//!
//! ```sh
//! RUSTFLAGS="--cfg nalfecs_loom" cargo test -p nalfecs --lib --release loom
//! ```
//!
//! The component locks (`parking_lot` read-write locks) are not modelled;
//! a loom mutex stands in for "every lock of the object container". The
//! code under test is the real one: [`PendingQueue`], [`ObjectIndices`],
//! [`RemovalSubscribers`] and [`ChangeTicks`].

use std::{any::Any, any::TypeId, sync::Arc};

use loom::thread;

use crate::{
    __private::{
        ChangeTicks, LockedObjects, ObjectComponents, ObjectIndices, ObjectPositions,
        PendingOperation, PendingQueue, RemovalSubscribers, Token,
    },
    ChangeTick, ObjectContainerIndex, ObjectIndexInObjectContainer,
    object_container_index::ContainerId,
    removal::{Queue, RemovalReceiver},
    sync::{AtomicBool, Mutex, Ordering},
};

/// An object container of `u32` objects; the mutex around it stands in for
/// its component locks.
#[derive(Default)]
struct Stored {
    positions: ObjectPositions,
    values: Vec<u32>,
}

impl LockedObjects<u32> for Stored {
    fn positions(&mut self) -> &mut ObjectPositions {
        &mut self.positions
    }

    fn push_components(&mut self, _token: &Token, object: u32, _tick: ChangeTick) {
        self.values.push(object);
    }

    fn swap_remove_components(&mut self, _token: &Token, position: usize) -> u32 {
        self.values.swap_remove(position)
    }

    fn with_components(
        &mut self,
        f: &mut dyn FnMut(&ObjectPositions, &mut crate::bulk::ComponentSlots<'_>),
    ) {
        f(&self.positions, &mut []);
    }
}

#[derive(Default)]
struct Objects {
    pending: PendingQueue<u32>,
    indices: ObjectIndices,
    locks: Mutex<Stored>,
}

impl Objects {
    /// What a view does when it is dropped: commits its operations (here
    /// adds), then tries to apply them without waiting.
    fn end_scope(&self, values: &[u32]) {
        let token = &Token::new();
        self.pending.commit(
            token,
            values
                .iter()
                .map(|&value| PendingOperation::Add(self.indices.reserve(token), value)),
        );
        self.apply(true);
    }

    /// What the generated `apply_pending` does: skips without operations,
    /// takes the locks (or gives up), then applies.
    fn apply(&self, try_only: bool) {
        if self.pending.is_empty() {
            return;
        }
        let mut locked = if try_only {
            match self.locks.try_lock() {
                Some(locked) => locked,
                None => return,
            }
        } else {
            self.locks.lock()
        };
        let token = &Token::new();
        drop(self.pending.apply(
            token,
            &self.indices,
            &mut *locked,
            ChangeTick::START,
            Vec::new(),
        ));
    }

    fn stored_values(&self) -> Vec<u32> {
        let mut values = self.locks.lock().values.clone();
        values.sort_unstable();
        values
    }
}

/// Two scopes end at the same time: each operation is applied exactly once,
/// by one of them or by a later access.
#[test]
fn loom_concurrent_scopes_apply_each_operation_once() {
    loom::model(|| {
        let container = Arc::new(Objects::default());
        let other = {
            let container = container.clone();
            thread::spawn(move || container.end_scope(&[1]))
        };
        container.end_scope(&[2]);
        other.join().unwrap();

        // What the scopes could not apply waits for the next access.
        container.apply(false);
        assert!(container.pending.is_empty());
        assert_eq!(container.stored_values(), [1, 2]);
    });
}

/// An access that starts after a scope ended (it saw the scope's flag)
/// applies the scope's operations, unless they are applied already: the
/// lock-free emptiness check never hides a committed operation.
#[test]
fn loom_an_access_after_a_scope_sees_its_operations() {
    loom::model(|| {
        let container = Arc::new(Objects::default());
        let ended = Arc::new(AtomicBool::new(false));
        let scope = {
            let (container, ended) = (container.clone(), ended.clone());
            thread::spawn(move || {
                container.end_scope(&[1]);
                ended.store(true, Ordering::Release);
            })
        };
        if ended.load(Ordering::Acquire) {
            container.apply(false);
            assert_eq!(container.stored_values(), [1]);
        }
        scope.join().unwrap();
    });
}

/// Removing an object whose add another scope commits concurrently: the
/// object ends up removed whichever is applied first.
#[test]
fn loom_removing_an_object_whose_add_is_concurrent() {
    loom::model(|| {
        let container = Arc::new(Objects::default());
        let token = &Token::new();
        let index = container.indices.reserve(token);
        let adding = {
            let container = container.clone();
            thread::spawn(move || {
                let token = &Token::new();
                container
                    .pending
                    .commit(token, [PendingOperation::Add(index, 7)]);
                container.apply(true);
            })
        };
        container
            .pending
            .commit(token, [PendingOperation::Remove(index)]);
        container.apply(true);
        adding.join().unwrap();

        container.apply(false);
        assert!(container.stored_values().is_empty());
        assert!(!container.indices.is_in_use(index));
    });
}

/// An object with no components, for publishing.
struct Item;

impl ObjectComponents for Item {
    fn component(&self, _: TypeId) -> Option<&dyn Any> {
        None
    }
}

/// Applies one removal batch the way the generated `apply_pending` does:
/// under the locks (here, the mutex holding the next batch number), starts
/// publishing, releases the locks, then publishes. Returns the batch number
/// and whether `subscribed` was set before the batch was applied.
fn apply_removal_batch(
    locks: &Mutex<usize>,
    subscribers: &RemovalSubscribers,
    subscribed: &AtomicBool,
) -> (usize, bool) {
    let token = &Token::new();
    let mut locked = locks.lock();
    let batch = *locked;
    *locked += 1;
    let subscribed_before = subscribed.load(Ordering::Acquire);
    let publishing = subscribers.start_publishing(token, true);
    drop(locked);
    if let Some(publishing) = publishing {
        let index = ObjectIndexInObjectContainer {
            slot: batch,
            version: 1,
        };
        publishing.publish(token, vec![(index, Item)]);
    }
    (batch, subscribed_before)
}

fn received_batches(receiver: &RemovalReceiver) -> Vec<usize> {
    receiver
        .drain()
        .map(|removed| removed.index().object_index_in_object_container.slot)
        .collect()
}

/// Two batches are applied concurrently while a subscriber joins:
/// - every subscriber receives the batches in the order they were applied;
/// - a subscriber that joined before a batch was applied receives it;
/// - one that joins concurrently receives a suffix of the batches.
#[test]
fn loom_removals_are_published_in_order_to_every_subscriber() {
    loom::model(|| {
        let subscribers = Arc::new(RemovalSubscribers::new(ObjectContainerIndex {
            container_id: ContainerId::unique(),
            position: 0,
        }));
        let locks = Arc::new(Mutex::new(0));
        let subscribed = Arc::new(AtomicBool::new(false));

        let early = Queue::new();
        subscribers.subscribe(&early);
        let early = RemovalReceiver::new(early);

        let appliers: Vec<_> = (0..2)
            .map(|_| {
                let (subscribers, locks, subscribed) =
                    (subscribers.clone(), locks.clone(), subscribed.clone());
                thread::spawn(move || apply_removal_batch(&locks, &subscribers, &subscribed))
            })
            .collect();
        let late = Queue::new();
        subscribers.subscribe(&late);
        subscribed.store(true, Ordering::Release);
        let late = RemovalReceiver::new(late);
        let applied: Vec<(usize, bool)> = appliers
            .into_iter()
            .map(|applier| applier.join().unwrap())
            .collect();

        assert_eq!(received_batches(&early), [0, 1]);
        let late_batches = received_batches(&late);
        assert!(
            [&[0, 1][..], &[1], &[]].contains(&&late_batches[..]),
            "a suffix of the batches, in order: {late_batches:?}"
        );
        for (batch, subscribed_before) in applied {
            if subscribed_before {
                assert!(late_batches.contains(&batch), "batch {batch} was missed");
            }
        }
    });
}

/// Ticks taken while holding a lock follow the order in which the lock was
/// held, even though the counter is relaxed.
#[test]
fn loom_ticks_follow_the_lock_order() {
    loom::model(|| {
        let change_ticks = Arc::new(ChangeTicks::default());
        let locks = Arc::new(Mutex::new(Vec::new()));
        let take_tick = |change_ticks: &ChangeTicks, locks: &Mutex<Vec<ChangeTick>>| {
            let mut taken = locks.lock();
            taken.push(change_ticks.next(&Token::new()));
        };
        let other = {
            let (change_ticks, locks) = (change_ticks.clone(), locks.clone());
            thread::spawn(move || take_tick(&change_ticks, &locks))
        };
        take_tick(&change_ticks, &locks);
        other.join().unwrap();

        let taken = locks.lock().clone();
        assert!(taken[0] < taken[1], "in lock order: {taken:?}");
    });
}
