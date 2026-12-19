use parking_lot::{Mutex, RecursiveRwLock, RecursiveRwLockWriteGuard};

use crate::{
    ObjectContainer, ObjectContainerIndex, ObjectIndex, WouldBlock, container::ObjectContainers,
    dyn_vec::DynVec, lock_scope::ApplyScope, object_container::ObjectIndices, view::WhenLocked,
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
    /// With [`WhenLocked::GiveUp`] it stops at the first operation it would have to wait for.
    /// That operation and the ones after it stay queued.
    ///
    /// # Panics
    ///
    /// If the current thread holds a view, or is applying queued operations already.
    #[track_caller]
    pub(crate) fn apply(
        &self,
        object_containers: &ObjectContainers,
        when_locked: WhenLocked,
    ) -> Result<(), WouldBlock> {
        let _scope = ApplyScope::enter();

        let mut batch = match when_locked {
            WhenLocked::Wait => self.batch.lock(),
            WhenLocked::GiveUp => self.batch.try_lock().ok_or(WouldBlock)?,
        };

        // What an earlier call left behind comes first.
        batch.apply(object_containers, when_locked)?;

        std::mem::swap(&mut batch.operations, &mut *self.queued.lock());
        batch.apply(object_containers, when_locked)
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
    fn apply(
        &mut self,
        object_containers: &ObjectContainers,
        when_locked: WhenLocked,
    ) -> Result<(), WouldBlock> {
        let Self {
            operations,
            applied,
        } = self;
        let mut locked: Option<LockedObjectContainer<'_>> = None;

        for operation in operations.iter_mut().skip(*applied) {
            let index = operation.object_container_index();

            if locked.as_ref().is_none_or(|locked| locked.index != index) {
                locked = None;
                // An index of another container may name no object container of this one.
                if let Some(object_container) = object_containers.get(index) {
                    locked = Some(LockedObjectContainer {
                        index,
                        object_container: object_container.as_ref(),
                        object_indices: write(object_container.object_indices(), when_locked)?,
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
        drop(locked);
        operations.clear();
        *applied = 0;

        Ok(())
    }
}

/// An object container whose objects can be changed.
struct LockedObjectContainer<'a> {
    index: ObjectContainerIndex,
    object_container: &'a dyn ObjectContainer,
    object_indices: RecursiveRwLockWriteGuard<'a, ObjectIndices>,
}

fn write<T: ?Sized>(
    lock: &RecursiveRwLock<T>,
    when_locked: WhenLocked,
) -> Result<RecursiveRwLockWriteGuard<'_, T>, WouldBlock> {
    match when_locked {
        WhenLocked::Wait => Ok(lock.write()),
        WhenLocked::GiveUp => lock.try_write().ok_or(WouldBlock),
    }
}
