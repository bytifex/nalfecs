use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

use bytifex_utils::containers::sbo_vec::SboVec;
use parking_lot::{Mutex, RecursiveRwLock, RecursiveRwLockWriteGuard};

use crate::{
    ObjectContainerIndex, ObjectIndex,
    container::ObjectContainers,
    dyn_vec::DynVec,
    gate::Gate,
    lock_scope::{self, ApplyScope},
    object_container::ErasedObjects,
    tick::{ChangeClock, Tick},
    would_block::WouldBlock,
};

/// A change to the objects of one or more object containers, to be applied later.
pub(crate) trait PendingOperation: Send {
    /// The number of object containers whose objects the operation changes.
    fn object_container_count(&self) -> usize;

    /// The `n`th of the object containers whose objects the operation changes.
    fn object_container_index(&self, n: usize) -> ObjectContainerIndex;

    /// Applies the change to `objects`, which are the objects of the `n`th object container.
    /// What it changes counts as changed at `tick`.
    fn apply(&mut self, n: usize, objects: &mut dyn ErasedObjects, tick: Tick);
}

/// Removes an object, if it exists.
pub(crate) struct RemoveObject {
    pub(crate) index: ObjectIndex,
}

impl PendingOperation for RemoveObject {
    fn object_container_count(&self) -> usize {
        1
    }

    fn object_container_index(&self, _n: usize) -> ObjectContainerIndex {
        self.index.object_container_index
    }

    fn apply(&mut self, _n: usize, objects: &mut dyn ErasedObjects, _tick: Tick) {
        objects.remove(self.index.object_index_in_object_container);
    }
}

/// The operations of a container that are queued and not applied yet.
#[derive(Default)]
pub(crate) struct PendingQueue {
    /// The operations queued since the last batch was taken, in the order they were queued.
    queued: Mutex<DynVec<dyn PendingOperation>>,
    /// The operations taken from `queued` to be applied. It is locked for as long as a thread
    /// applies, which keeps the operations in order.
    batch: Mutex<Batch>,
    /// False only if `queued` and `batch` hold nothing to apply. It lets a thread skip both
    /// locks when nothing is queued.
    maybe_pending: AtomicBool,
}

// For Android, clippy 1.100 asks for `const` initializers although these are `const` already.
#[allow(clippy::missing_const_for_thread_local)]
mod thread_locals {
    use std::cell::{Cell, RefCell};

    thread_local! {
        /// Whether a buffer of the current thread holds an operation. It spares a view that
        /// queued nothing the walk over the buffers when it ends.
        pub(super) static HAS_BUFFERED: Cell<bool> = const { Cell::new(false) };
        /// What the current thread queued while it held a view, per queue. A buffer stays
        /// here, empty, after its operations are handed over, so that it keeps its memory.
        pub(super) static BUFFERS: RefCell<Vec<super::Buffer>> = const { RefCell::new(Vec::new()) };
    }
}

use thread_locals::{BUFFERS, HAS_BUFFERED};

/// The operations that one thread queued for one queue while it held a view, in the order
/// they were queued.
///
/// They wait here for the thread's last view to end. Queuing them needs no lock then, which
/// is what keeps threads that queue at the same time from waiting for each other: with the
/// queue's mutex per operation, 4 threads took 10 to 20 times as long per operation as 1
/// (rustc 1.100.1).
struct Buffer {
    /// Weak, so that a thread that once queued for a container doesn't keep its queue alive.
    queue: Weak<PendingQueue>,
    operations: DynVec<dyn PendingOperation>,
}

/// Moves what the current thread queued while it held views into the queues it is for.
///
/// To be called when the thread's last view ends. `viewed` is the queue of that view's
/// container.
pub(crate) fn hand_over_buffered(viewed: &Arc<PendingQueue>) {
    if !HAS_BUFFERED.replace(false) {
        return;
    }

    // What may run code of the user when it is dropped: a queue whose container is gone
    // drops its operations. Dropped below, where the buffers are no longer borrowed, so that
    // such code can queue operations.
    let mut queues = SboVec::<Arc<PendingQueue>, 2>::new();
    let mut orphaned = SboVec::<DynVec<dyn PendingOperation>, 1>::new();

    // The buffers are gone only while the thread ends, and their operations with them.
    let _ = BUFFERS.try_with(|buffers| {
        buffers.borrow_mut().retain_mut(|buffer| {
            if buffer.operations.is_empty() {
                return buffer.queue.strong_count() > 0;
            }

            // The usual case: the view's container is alive, so there is nothing to ask.
            if std::ptr::eq(buffer.queue.as_ptr(), Arc::as_ptr(viewed)) {
                viewed.take_over(&mut buffer.operations);
                return true;
            }

            match buffer.queue.upgrade() {
                Some(queue) => {
                    queue.take_over(&mut buffer.operations);
                    queues.push(queue);
                    true
                }
                None => {
                    orphaned.push(std::mem::take(&mut buffer.operations));
                    false
                }
            }
        });
    });
}

impl PendingQueue {
    /// Queues `operation` behind the operations that the current thread queued before.
    ///
    /// While the thread holds a view, the operation waits in the thread's buffer and reaches
    /// the queue when the thread's last view ends. Other threads don't see it until then.
    pub(crate) fn push<O: PendingOperation + 'static>(self: &Arc<Self>, operation: O) {
        let mut operation = Some(operation);

        if lock_scope::held_views() > 0 {
            // The buffers are gone only while the thread ends: the queue takes it then.
            let _ = BUFFERS.try_with(|buffers| {
                let mut buffers = buffers.borrow_mut();
                let position = buffers
                    .iter()
                    .position(|buffer| std::ptr::eq(buffer.queue.as_ptr(), Arc::as_ptr(self)));
                let buffer = match position {
                    Some(position) => &mut buffers[position],
                    None => {
                        buffers.push(Buffer {
                            queue: Arc::downgrade(self),
                            operations: DynVec::new(),
                        });
                        buffers.last_mut().expect("a buffer was pushed")
                    }
                };

                if let Some(operation) = operation.take() {
                    buffer.operations.push(operation, |operation| operation);
                    HAS_BUFFERED.set(true);
                }
            });
        }

        if let Some(operation) = operation {
            self.queued.lock().push(operation, |operation| operation);
            self.maybe_pending.store(true, Ordering::Release);
        }
    }

    /// Moves `operations` behind the queued ones, in their order.
    fn take_over(&self, operations: &mut DynVec<dyn PendingOperation>) {
        self.queued.lock().append(operations);
        self.maybe_pending.store(true, Ordering::Release);
    }

    /// Applies the operations queued before the call to the objects in `object_containers`, in
    /// the order they were queued.
    ///
    /// It waits for the object containers it needs, and closes `gate` while it does. Each
    /// object container it locks gets a new tick from `clock` for its changes.
    ///
    /// # Panics
    ///
    /// If the current thread holds a view, or is applying queued operations already.
    #[track_caller]
    pub(crate) fn apply(
        &self,
        object_containers: &ObjectContainers,
        gate: &Gate,
        clock: &ChangeClock,
    ) {
        let _scope = ApplyScope::enter();
        let mut batch = self.batch.lock();

        match self.apply_batches(&mut batch, object_containers, WhenBusy::Wait(gate), clock) {
            Ok(()) => {}
            Err(WouldBlock) => unreachable!("waiting for a lock doesn't fail"),
        }
    }

    /// Applies queued operations without waiting, in the order they were queued. It stops at
    /// the first one whose object container is locked by other threads.
    ///
    /// It does nothing if the current thread holds a view or is applying queued operations
    /// already, or if another thread is applying.
    pub(crate) fn try_apply(&self, object_containers: &ObjectContainers, clock: &ChangeClock) {
        if !self.maybe_pending.load(Ordering::Acquire) {
            return;
        }
        let Some(_scope) = ApplyScope::try_enter() else {
            return;
        };
        let Some(mut batch) = self.batch.try_lock() else {
            return;
        };

        // An operation that had to stay queued is tried again by a later call.
        let _ = self.apply_batches(&mut batch, object_containers, WhenBusy::GiveUp, clock);
    }

    /// Applies what is left of `batch`, and then the operations queued so far.
    fn apply_batches(
        &self,
        batch: &mut Batch,
        object_containers: &ObjectContainers,
        when_busy: WhenBusy<'_>,
        clock: &ChangeClock,
    ) -> Result<(), WouldBlock> {
        // Operations stay behind if this function fails or an operation panics.
        let mut mark_pending = MarkPendingOnDrop {
            maybe_pending: &self.maybe_pending,
            is_armed: true,
        };

        batch.apply(object_containers, when_busy, clock)?;

        // Cleared before the queued operations are taken, so that an operation queued after
        // that sets it again.
        self.maybe_pending.store(false, Ordering::Release);
        std::mem::swap(&mut batch.operations, &mut *self.queued.lock());
        batch.apply(object_containers, when_busy, clock)?;

        mark_pending.is_armed = false;
        Ok(())
    }
}

/// Sets `maybe_pending` when it is dropped while armed.
struct MarkPendingOnDrop<'a> {
    maybe_pending: &'a AtomicBool,
    is_armed: bool,
}

impl Drop for MarkPendingOnDrop<'_> {
    fn drop(&mut self) {
        if self.is_armed {
            self.maybe_pending.store(true, Ordering::Release);
        }
    }
}

/// What applying does when an object container is locked by other threads.
#[derive(Clone, Copy)]
enum WhenBusy<'a> {
    /// Waits for the object container, with the gate closed meanwhile.
    Wait(&'a Gate),
    /// Leaves the operation and the ones behind it for a later call.
    GiveUp,
}

#[derive(Default)]
struct Batch {
    operations: DynVec<dyn PendingOperation>,
    /// The number of operations at the front of `operations` that are applied entirely.
    applied: usize,
    /// The number of object containers that the operation behind those is applied to already.
    applied_object_containers: usize,
}

impl Batch {
    /// Applies the operations that are not applied yet, and empties the batch once all are.
    ///
    /// One object container is locked at a time, and it is released before the next one is
    /// waited for.
    fn apply(
        &mut self,
        object_containers: &ObjectContainers,
        when_busy: WhenBusy<'_>,
        clock: &ChangeClock,
    ) -> Result<(), WouldBlock> {
        let Self {
            operations,
            applied,
            applied_object_containers,
        } = self;
        let mut locked: Option<LockedObjectContainer<'_>> = None;

        for operation in operations.iter_mut().skip(*applied) {
            while *applied_object_containers < operation.object_container_count() {
                let n = *applied_object_containers;
                let index = operation.object_container_index(n);

                if locked.as_ref().is_none_or(|locked| locked.index != index) {
                    if let Some(previous) = locked.take() {
                        previous.release();
                    }
                    // An index of another container may name no object container of this one.
                    if let Some(object_container) = object_containers.get(index.position()) {
                        let objects = write(object_container.objects(), when_busy)?;
                        locked = Some(LockedObjectContainer {
                            index,
                            objects,
                            tick: clock.next(),
                        });
                    }
                }

                // Counted first, so that a change that panics is not applied again.
                *applied_object_containers += 1;
                if let Some(locked) = &mut locked {
                    operation.apply(n, &mut *locked.objects, locked.tick);
                }
            }

            *applied += 1;
            *applied_object_containers = 0;
        }

        // The operations are dropped without a lock held.
        if let Some(locked) = locked {
            locked.release();
        }
        operations.clear();
        *applied = 0;

        Ok(())
    }
}

/// An object container whose objects can be changed.
struct LockedObjectContainer<'a> {
    index: ObjectContainerIndex,
    objects: RecursiveRwLockWriteGuard<'a, dyn ErasedObjects>,
    /// The tick of the changes that are made while it is locked.
    tick: Tick,
}

impl LockedObjectContainer<'_> {
    /// Releases the object container to the threads that wait for it, before any thread that
    /// arrives later can lock it.
    fn release(self) {
        RecursiveRwLockWriteGuard::unlock_fair(self.objects);
    }
}

/// Locks `lock` for writing, or fails if `when_busy` says not to wait for it.
fn write<'a, T: ?Sized>(
    lock: &'a RecursiveRwLock<T>,
    when_busy: WhenBusy<'_>,
) -> Result<RecursiveRwLockWriteGuard<'a, T>, WouldBlock> {
    match when_busy {
        WhenBusy::Wait(gate) => Ok(gate.write(lock)),
        WhenBusy::GiveUp => lock.try_write().ok_or(WouldBlock),
    }
}
