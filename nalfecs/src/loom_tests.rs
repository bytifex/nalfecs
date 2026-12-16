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

/// Queued writes that only write, applied holding the object positions for
/// reading and only the components they write (see
/// `PendingQueue::apply_writes`). Two components, each behind its own
/// read-write lock, like the component locks; the object positions behind a
/// third. Each write is a bulk update that turns a component's value `v`
/// into `v * 10 + digit`, so the final value spells out the order the
/// writes were applied in.
mod writes_only {
    use std::{any::TypeId, sync::Arc};

    use loom::{
        sync::{
            RwLock,
            atomic::{AtomicBool, Ordering},
        },
        thread,
    };

    use crate::{
        __private::{
            ObjectPositions, PendingOperation, PendingQueue, QueueSummary, Token, component_bit,
        },
        ChangeTick, ObjectContainerIndex,
        bulk::{BulkUpdate, ComponentSlots, Slot},
        object_container_index::ContainerId,
        writes::Panic,
    };

    /// The two components, as marker types: their `TypeId`s key the slots.
    struct Position;
    struct Velocity;

    /// Appends `digit` to the value of the component `component`.
    struct Append {
        component: TypeId,
        digit: i64,
    }

    impl BulkUpdate for Append {
        fn apply(
            &self,
            _object_container_index: ObjectContainerIndex,
            _positions: &ObjectPositions,
            slots: &mut ComponentSlots<'_>,
            _tick: ChangeTick,
            _panic: &mut Panic,
        ) {
            for (type_id, slot) in slots.iter_mut() {
                if *type_id == self.component
                    && let Slot::Mut(value) = slot
                {
                    let value = value.downcast_mut::<i64>().expect("an i64 component");
                    *value = *value * 10 + self.digit;
                }
            }
        }
    }

    /// The slot of a component locked for writing, or not locked.
    fn slot<'a>(guard: &'a mut Option<loom::sync::RwLockWriteGuard<'_, i64>>) -> Slot<'a> {
        match guard {
            Some(guard) => Slot::Mut(&mut **guard as &mut dyn std::any::Any),
            None => Slot::Empty,
        }
    }

    #[derive(Default)]
    struct Model {
        pending: PendingQueue<u32>,
        objects: RwLock<()>,
        position: RwLock<i64>,
        velocity: RwLock<i64>,
    }

    const POSITION: u64 = component_bit(0);
    const VELOCITY: u64 = component_bit(1);

    impl Model {
        /// Queues appending `digit` to the component with the bit `bit`.
        fn queue(&self, bit: u64, digit: i64) {
            let component = if bit == POSITION {
                TypeId::of::<Position>()
            } else {
                TypeId::of::<Velocity>()
            };
            let index = ObjectContainerIndex {
                container_id: ContainerId::unique(),
                position: 0,
            };
            self.pending.commit(
                &Token::new(),
                [PendingOperation::Bulk(
                    Arc::new(Append { component, digit }),
                    index,
                    bit,
                    0,
                )],
            );
        }

        /// What the generated `apply_pending` does for a queue of writes:
        /// one snapshot of what they change, the object positions for
        /// reading, the written components for writing (in id order), then
        /// the run of operations those locks cover. Gives up if `try_only`
        /// and a lock is held.
        fn apply(&self, try_only: bool) {
            if self.pending.is_empty() {
                return;
            }
            let plan = self.pending.summary();
            assert!(!plan.structural, "these models only queue writes");
            macro_rules! lock {
                ($lock:expr, $how:ident, $try_how:ident) => {
                    if try_only {
                        match $lock.$try_how() {
                            Ok(guard) => guard,
                            Err(_) => return,
                        }
                    } else {
                        $lock.$how().unwrap()
                    }
                };
            }
            let objects = lock!(self.objects, read, try_read);
            let mut position = if plan.written & POSITION != 0 {
                Some(lock!(self.position, write, try_write))
            } else {
                None
            };
            let mut velocity = if plan.written & VELOCITY != 0 {
                Some(lock!(self.velocity, write, try_write))
            } else {
                None
            };
            let mut slots = [
                (TypeId::of::<Position>(), slot(&mut position)),
                (TypeId::of::<Velocity>(), slot(&mut velocity)),
            ];
            let positions = ObjectPositions::default();
            drop(self.pending.apply_writes(
                &Token::new(),
                &positions,
                &mut slots,
                ChangeTick::START,
                plan,
                Vec::new(),
            ));
            drop(objects);
        }

        /// What a view does before it reads the component with the bit
        /// `bit`: waits for the queued writes of it, applying them.
        fn read(&self, bit: u64) -> i64 {
            if self.pending.summary().blocks(bit) {
                self.apply(false);
            }
            let _objects = self.objects.read().unwrap();
            if bit == POSITION {
                *self.position.read().unwrap()
            } else {
                *self.velocity.read().unwrap()
            }
        }
    }

    /// Writes of one component, queued in order, are applied in that order,
    /// even by two threads trying to apply at the same time. Three threads
    /// over four locks have too many interleavings to check them all in
    /// reasonable time: loom checks every one with at most three preemptions,
    /// which is where ordering bugs show up.
    #[test]
    fn loom_writes_of_a_component_keep_their_order_across_appliers() {
        let mut builder = loom::model::Builder::new();
        builder.preemption_bound = Some(3);
        builder.check(|| {
            let model = Arc::new(Model::default());
            let appliers: Vec<_> = (0..2)
                .map(|_| {
                    let model = model.clone();
                    thread::spawn(move || model.apply(true))
                })
                .collect();
            model.queue(POSITION, 1);
            model.queue(POSITION, 2);
            for applier in appliers {
                applier.join().unwrap();
            }
            model.apply(false);
            assert!(model.pending.is_empty());
            assert_eq!(*model.position.read().unwrap(), 12, "applied out of order");
        });
    }

    /// A reader that starts after a write of what it reads was queued sees
    /// it: whether it applies the write, or another thread is applying it
    /// (then the summary no longer shows it, and the component's lock makes
    /// the reader wait).
    #[test]
    fn loom_a_reader_sees_the_writes_queued_before_it() {
        loom::model(|| {
            let model = Arc::new(Model::default());
            let queued = Arc::new(AtomicBool::new(false));
            let writer = {
                let (model, queued) = (model.clone(), queued.clone());
                thread::spawn(move || {
                    model.queue(POSITION, 5);
                    queued.store(true, Ordering::Release);
                    model.apply(true);
                })
            };
            while !queued.load(Ordering::Acquire) {
                thread::yield_now();
            }
            assert_eq!(model.read(POSITION), 5, "the reader missed the write");
            writer.join().unwrap();
        });
    }

    /// While writes of one component are being taken and applied, writes of
    /// another are queued: the summary never stops showing a write that is
    /// still queued, so its readers still wait for it.
    #[test]
    fn loom_the_summary_never_hides_a_queued_write() {
        loom::model(|| {
            let model = Arc::new(Model::default());
            model.queue(POSITION, 1);
            let applier = {
                let model = model.clone();
                thread::spawn(move || model.apply(true))
            };
            let committer = {
                let model = model.clone();
                thread::spawn(move || model.queue(VELOCITY, 1))
            };
            applier.join().unwrap();
            committer.join().unwrap();

            let summary: QueueSummary = model.pending.summary();
            let applied = |lock: &RwLock<i64>| *lock.read().unwrap() == 1;
            assert!(
                applied(&model.position) || summary.written & POSITION != 0,
                "a queued position write is hidden"
            );
            assert!(
                applied(&model.velocity) || summary.written & VELOCITY != 0,
                "a queued velocity write is hidden"
            );
            assert_eq!(model.pending.is_empty(), summary.is_empty());
        });
    }
}
