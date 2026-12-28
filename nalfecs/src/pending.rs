use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::{Mutex, RwLock, RwLockWriteGuard};

use crate::{
    ObjectContainerIndex, ObjectIndex,
    apply_scope::ApplyScope,
    container::ObjectContainers,
    dyn_vec::DynVec,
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

impl PendingQueue {
    /// Moves `operations` behind the queued ones, in their order. `operations` is left empty,
    /// with memory to fill again: its own, or the queue's if nothing was queued.
    pub(crate) fn take_over(&self, operations: &mut DynVec<dyn PendingOperation>) {
        {
            let mut queued = self.queued.lock();
            if queued.is_empty() {
                // Nothing is queued to stay in front, so the two change places and no
                // operation is copied.
                std::mem::swap(&mut *queued, operations);
            } else {
                queued.append(operations);
            }
        }
        self.maybe_pending.store(true, Ordering::Release);
    }

    /// Applies `operations` at once, from the memory they are in, if nothing is queued in
    /// front of them and no thread is applying. An operation that would have to wait for a
    /// lock stays queued, with the ones behind it, in front of what is queued later.
    ///
    /// Otherwise it moves them behind the queued ones like [`take_over`](Self::take_over).
    pub(crate) fn apply_or_take_over(
        &self,
        operations: &mut DynVec<dyn PendingOperation>,
        object_containers: &ObjectContainers,
        clock: &ChangeClock,
    ) {
        if !self.maybe_pending.load(Ordering::Acquire)
            && let Some(_scope) = ApplyScope::try_enter()
            && let Some(mut batch) = self.batch.try_lock()
            // No thread is applying while the batch is locked here, so the flag is exact now.
            && !self.maybe_pending.load(Ordering::Acquire)
            && batch.operations.is_empty()
        {
            // The operations become the batch. What other threads queue from now on comes
            // behind them.
            std::mem::swap(&mut batch.operations, operations);
            // Operations stay in the batch if one can't be applied or panics.
            let mut mark_pending = MarkPendingOnDrop {
                maybe_pending: &self.maybe_pending,
                is_armed: true,
            };
            if batch
                .apply(object_containers, WhenBusy::GiveUp, clock)
                .is_ok()
            {
                mark_pending.is_armed = false;
            }
            return;
        }

        self.take_over(operations);
    }

    /// Applies the operations queued before the call to the objects in `object_containers`, in
    /// the order they were queued, and behind them `operations`, which are a guard's and not
    /// empty if they are given.
    ///
    /// It waits for the object containers it needs. Each object container it locks that
    /// tracks changes gets a new tick from `clock` for its changes.
    ///
    /// # Panics
    ///
    /// If the current thread is applying queued operations already.
    #[track_caller]
    pub(crate) fn apply(
        &self,
        operations: Option<&mut DynVec<dyn PendingOperation>>,
        object_containers: &ObjectContainers,
        clock: &ChangeClock,
    ) {
        let _scope = ApplyScope::enter();
        let mut batch = self.batch.lock();
        // No thread is applying while the batch is locked here, so the flag is exact now.
        let nothing_is_queued =
            !self.maybe_pending.load(Ordering::Acquire) && batch.operations.is_empty();

        match operations {
            Some(operations) if nothing_is_queued => {
                // The guard's operations become the batch, without a way through the queue.
                // What other threads queue from now on comes behind them.
                std::mem::swap(&mut batch.operations, operations);
                // Operations stay in the batch if one panics.
                let mut mark_pending = MarkPendingOnDrop {
                    maybe_pending: &self.maybe_pending,
                    is_armed: true,
                };
                match batch.apply(object_containers, WhenBusy::Wait, clock) {
                    Ok(()) => {}
                    Err(WouldBlock) => unreachable!("waiting for a lock doesn't fail"),
                }
                mark_pending.is_armed = false;

                if !self.maybe_pending.load(Ordering::Acquire) {
                    return;
                }
            }
            Some(operations) => self.take_over(operations),
            None if nothing_is_queued => return,
            None => {}
        }

        match self.apply_batches(&mut batch, object_containers, WhenBusy::Wait, clock) {
            Ok(()) => {}
            Err(WouldBlock) => unreachable!("waiting for a lock doesn't fail"),
        }
    }

    /// Applies queued operations without waiting, in the order they were queued. It stops at
    /// the first one whose object container is locked by other threads.
    ///
    /// It does nothing if the current thread is applying queued operations already, or if
    /// another thread is applying. The caller's guard must not have a session.
    // Inlined for the reason given at `ChangeClock::latest`: a session that finds nothing
    // queued, when it starts and when it ends, only reads the flag.
    #[inline]
    pub(crate) fn try_apply(&self, object_containers: &ObjectContainers, clock: &ChangeClock) {
        if self.maybe_pending.load(Ordering::Acquire) {
            self.try_apply_queued(object_containers, clock);
        }
    }

    /// [`try_apply`](Self::try_apply), once the flag says that something may be queued.
    fn try_apply_queued(&self, object_containers: &ObjectContainers, clock: &ChangeClock) {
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
        when_busy: WhenBusy,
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
enum WhenBusy {
    /// Waits for the object container.
    Wait,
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
    #[inline]
    fn apply(
        &mut self,
        object_containers: &ObjectContainers,
        when_busy: WhenBusy,
        clock: &ChangeClock,
    ) -> Result<(), WouldBlock> {
        // Decided here, so that a batch without operations costs no call. That is the batch
        // at the start of most rounds.
        if self.operations.is_empty() {
            return Ok(());
        }

        self.apply_operations(object_containers, when_busy, clock)
    }

    /// [`apply`](Self::apply) for a batch that has operations.
    fn apply_operations(
        &mut self,
        object_containers: &ObjectContainers,
        when_busy: WhenBusy,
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
                        // An object type that tracks no component records no tick, not
                        // even when its objects are added, so it needs no new one.
                        let tick = if objects.added_at().is_some() {
                            clock.next()
                        } else {
                            0
                        };
                        locked = Some(LockedObjectContainer {
                            index,
                            objects,
                            tick,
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
        // Reset first: an operation's `Drop` that panics leaves the batch empty, and an empty
        // batch has nothing applied.
        *applied = 0;
        operations.clear();

        Ok(())
    }
}

/// An object container whose objects can be changed.
struct LockedObjectContainer<'a> {
    index: ObjectContainerIndex,
    objects: RwLockWriteGuard<'a, dyn ErasedObjects>,
    /// The tick of the changes that are made while it is locked.
    tick: Tick,
}

impl LockedObjectContainer<'_> {
    /// Releases the object container to the threads that wait for it, before any thread that
    /// arrives later can lock it.
    fn release(self) {
        RwLockWriteGuard::unlock_fair(self.objects);
    }
}

/// Locks `lock` for writing, or fails if `when_busy` says not to wait for it.
fn write<T: ?Sized>(
    lock: &RwLock<T>,
    when_busy: WhenBusy,
) -> Result<RwLockWriteGuard<'_, T>, WouldBlock> {
    match when_busy {
        WhenBusy::Wait => Ok(lock.write()),
        WhenBusy::GiveUp => lock.try_write().ok_or(WouldBlock),
    }
}
