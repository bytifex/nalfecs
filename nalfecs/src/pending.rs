use parking_lot::{Mutex, RecursiveRwLock, RecursiveRwLockWriteGuard};

use crate::{
    ObjectContainer, ObjectContainerIndex, ObjectIndex, container::ObjectContainers,
    dyn_vec::DynVec, gate::Gate, lock_scope::ApplyScope, object_container::ObjectIndices,
};

/// A change to the objects of one object container, to be applied later.
pub(crate) trait PendingOperation: Send {
    fn object_container_index(&self) -> ObjectContainerIndex;

    /// Applies the change. `object_indices` are the object indices of `object_container`, which
    /// the caller holds locked for writing.
    fn apply(&mut self, object_container: &dyn ObjectContainer, object_indices: &mut ObjectIndices);
}

/// Removes an object, if it exists.
pub(crate) struct RemoveObject {
    pub(crate) index: ObjectIndex,
}

impl PendingOperation for RemoveObject {
    fn object_container_index(&self) -> ObjectContainerIndex {
        self.index.object_container_index
    }

    fn apply(
        &mut self,
        object_container: &dyn ObjectContainer,
        object_indices: &mut ObjectIndices,
    ) {
        object_container.remove_locked(object_indices, self.index.object_index_in_object_container);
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
}

impl PendingQueue {
    pub(crate) fn push<O: PendingOperation + 'static>(&self, operation: O) {
        self.queued.lock().push(operation, |operation| operation);
    }

    /// Applies the operations queued before the call to the objects in `object_containers`, in
    /// the order they were queued.
    ///
    /// It waits for the object containers it needs, and closes `gate` while it does.
    ///
    /// # Panics
    ///
    /// If the current thread holds a view, or is applying queued operations already.
    #[track_caller]
    pub(crate) fn apply(&self, object_containers: &ObjectContainers, gate: &Gate) {
        let _scope = ApplyScope::enter();
        let mut batch = self.batch.lock();

        // What a call that panicked left behind comes first.
        batch.apply(object_containers, gate);

        std::mem::swap(&mut batch.operations, &mut *self.queued.lock());
        batch.apply(object_containers, gate);
    }
}

#[derive(Default)]
struct Batch {
    operations: DynVec<dyn PendingOperation>,
    /// The number of operations at the front of `operations` that are applied already.
    applied: usize,
}

impl Batch {
    /// Applies the operations that are not applied yet, and empties the batch once all are.
    ///
    /// One object container is locked at a time, and it is released before the next one is
    /// waited for.
    fn apply(&mut self, object_containers: &ObjectContainers, gate: &Gate) {
        let Self {
            operations,
            applied,
        } = self;
        let mut locked: Option<LockedObjectContainer<'_>> = None;

        for operation in operations.iter_mut().skip(*applied) {
            let index = operation.object_container_index();

            if locked.as_ref().is_none_or(|locked| locked.index != index) {
                if let Some(previous) = locked.take() {
                    previous.release();
                }
                // An index of another container may name no object container of this one.
                if let Some(object_container) = object_containers.get(index) {
                    locked = Some(LockedObjectContainer {
                        index,
                        object_container: object_container.as_ref(),
                        object_indices: write(object_container.object_indices(), gate),
                    });
                }
            }

            // Counted first, so that an operation that panics is not applied again.
            *applied += 1;
            if let Some(locked) = &mut locked {
                operation.apply(locked.object_container, &mut locked.object_indices);
            }
        }

        // The operations are dropped without a lock held.
        if let Some(locked) = locked {
            locked.release();
        }
        operations.clear();
        *applied = 0;
    }
}

/// An object container whose objects can be changed.
struct LockedObjectContainer<'a> {
    index: ObjectContainerIndex,
    object_container: &'a dyn ObjectContainer,
    object_indices: RecursiveRwLockWriteGuard<'a, ObjectIndices>,
}

impl LockedObjectContainer<'_> {
    /// Releases the object container to the threads that wait for it, before any thread that
    /// arrives later can lock it.
    fn release(self) {
        RecursiveRwLockWriteGuard::unlock_fair(self.object_indices);
    }
}

/// Locks `lock` for writing.
///
/// A thread that has to wait for the lock closes `gate` meanwhile. The lock's readers can then
/// finish, and no thread without a lock becomes a new reader, so the wait ends.
fn write<'a, T: ?Sized>(
    lock: &'a RecursiveRwLock<T>,
    gate: &Gate,
) -> RecursiveRwLockWriteGuard<'a, T> {
    if let Some(guard) = lock.try_write() {
        return guard;
    }

    let closed_gate = gate.close();
    let guard = lock.write();
    closed_gate.open();

    guard
}
