use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
};

use parking_lot::Mutex;

use crate::{
    __private::{LockMode, PendingOperation, Token},
    Container, Object, ObjectContainerFor, ObjectIndex, ObjectIndexInObjectContainer,
    ObjectNotAdded,
    inline_vec::InlineVec,
};

/// Queues adds and removes inside a [`Container::deferred`] or
/// [`Container::deferred_async`] scope. When the scope ends, they are
/// committed together, in the order they were queued, and applied as soon as
/// the object containers they change are free: right away if no view holds
/// them, otherwise by the next access that finds them free.
///
/// Queuing never waits for a component lock, so it can be used while
/// iterating a view. A `Deferred` only exists inside its scope and cannot be
/// moved out of it. Its operations are committed even if the scope panics or
/// its future is dropped.
pub struct Deferred<'c> {
    container: &'c Container,
    /// The operations queued in this scope.
    local: Mutex<Local>,
}

/// How many object types a scope changes without allocating its list of
/// them. An entry is small and the scope is never moved, so the room costs
/// little.
const INLINE_OBJECT_TYPES: usize = 4;

/// The operations of a scope, one entry per object container it changes,
/// with the container's position in the `Container`. Scopes changing up to
/// [`INLINE_OBJECT_TYPES`] keep them inline: they allocate no list of them.
#[derive(Default)]
struct Local {
    entries: InlineVec<(usize, LocalOperations), INLINE_OBJECT_TYPES>,
}

impl Local {
    /// The entry of the object container at `position`, made with `new` if
    /// there is none yet.
    fn entry(
        &mut self,
        position: usize,
        new: impl FnOnce() -> LocalOperations,
    ) -> &mut LocalOperations {
        let found = self
            .entries
            .iter()
            .position(|(local, _)| *local == position);
        let index = found.unwrap_or_else(|| {
            self.entries.push((position, new()));
            self.entries.len() - 1
        });
        &mut self.entries.get_mut(index).expect("found or just pushed").1
    }

    /// Takes every entry, in the order they were made.
    fn take_all(&mut self) -> impl Iterator<Item = (usize, LocalOperations)> + '_ {
        self.entries.drain()
    }
}

/// The operations a scope queued for one object type `T`, without naming
/// `T`: made by [`ObjectContainer::local_operations`](crate::ObjectContainer),
/// which knows it.
#[doc(hidden)]
pub struct LocalOperations {
    /// A `Vec<PendingOperation<T>>`, borrowed from the object container's
    /// queue.
    operations: Box<dyn Any + Send>,
    /// Queues the removal of an object: [`push_remove::<T>`].
    push_remove: fn(&mut (dyn Any + Send), ObjectIndexInObjectContainer),
    /// Appends them to the queue of the object container at a position:
    /// [`commit::<T>`].
    commit: fn(&Container, usize, Box<dyn Any + Send>),
}

impl LocalOperations {
    /// The operations of a scope for `T` objects, in a buffer borrowed from
    /// `container`'s queue.
    pub fn new<T>(container: &T::Container, token: &Token) -> Self
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        Self {
            operations: container.pending(token).buffer(token),
            push_remove: push_remove::<T>,
            commit: commit::<T>,
        }
    }

    fn operations<T: 'static>(&mut self) -> &mut Vec<PendingOperation<T>> {
        self.operations
            .downcast_mut()
            .expect("an object container stores one object type")
    }
}

impl std::fmt::Debug for Deferred<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deferred")
            .field("container", self.container)
            .finish_non_exhaustive()
    }
}

impl<'c> Deferred<'c> {
    #[inline]
    pub(crate) fn new(container: &'c Container) -> Self {
        Self {
            container,
            local: Mutex::new(Local::default()),
        }
    }

    /// Queues `object` to be added and returns its index right away. The
    /// object becomes visible to views once the scope has ended and its
    /// operations are applied.
    ///
    /// # Errors
    ///
    /// [`ObjectNotAdded`], which gives the object back, if the container has
    /// no object container for `T`.
    pub fn add<T>(&self, object: T) -> Result<ObjectIndex, ObjectNotAdded<T>>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let Some((object_container_index, object_container)) =
            self.container.object_container_for::<T>()
        else {
            return Err(ObjectNotAdded::new(object));
        };
        let token = &Token::new();
        let index = object_container.indices(token).reserve(token);
        self.local
            .lock()
            .entry(object_container_index.position, || {
                LocalOperations::new::<T>(object_container, token)
            })
            .operations::<T>()
            .push(PendingOperation::Add(index, object));
        Ok(ObjectIndex::new(object_container_index, index))
    }

    /// Queues the removal of the object at `index`, whatever its type. It
    /// may also be an object queued by [`Deferred::add`] and not applied
    /// yet, in this scope or another one. Returns `false` (and queues
    /// nothing) if there is no such object: it was removed already, or
    /// `index` was made by another `Container`. Removing an object twice
    /// before the first removal is applied returns `true` both times, and
    /// removes it once.
    pub fn remove(&self, index: ObjectIndex) -> bool {
        let Some(object_container) = self.container.object_container_of(index) else {
            return false;
        };
        let token = &Token::new();
        let index_in_object_container = index.object_index_in_object_container;
        if !object_container.is_in_use(token, index_in_object_container) {
            return false;
        }
        let mut local = self.local.lock();
        let local = local.entry(index.object_container_index.position, || {
            object_container.local_operations(token)
        });
        (local.push_remove)(&mut *local.operations, index_in_object_container);
        true
    }
}

impl Deferred<'_> {
    /// Ends the scope: commits its operations, and tries to apply them in
    /// every object container it changed, without waiting.
    ///
    /// # Panics
    ///
    /// If the destructor of a removed component panics. Everything is still
    /// committed, and the other object containers are still tried first.
    #[track_caller]
    pub(crate) fn end(mut self) {
        let container = self.container;
        let mut first_panic = None;
        for (position, local) in self.local.get_mut().take_all() {
            (local.commit)(container, position, local.operations);
            let try_apply = || container.apply_pending_at(position, LockMode::Try);
            if let Err(panic) = catch_unwind(AssertUnwindSafe(try_apply)) {
                first_panic.get_or_insert(panic);
            }
        }
        if let Some(panic) = first_panic {
            resume_unwind(panic);
        }
    }
}

/// Commits what the scope has not committed yet, so the next access applies
/// it: everything if the scope panicked or its future was dropped. Only
/// appends to the object containers' queues, which never waits for a
/// component lock and cannot panic.
impl Drop for Deferred<'_> {
    fn drop(&mut self) {
        let container = self.container;
        for (position, local) in self.local.get_mut().take_all() {
            (local.commit)(container, position, local.operations);
        }
    }
}

fn push_remove<T: 'static>(operations: &mut (dyn Any + Send), index: ObjectIndexInObjectContainer) {
    operations
        .downcast_mut::<Vec<PendingOperation<T>>>()
        .expect("queued for this object type")
        .push(PendingOperation::Remove(index));
}

fn commit<T>(container: &Container, position: usize, operations: Box<dyn Any + Send>)
where
    T: Object + 'static,
    T::Container: ObjectContainerFor<T>,
{
    let operations = operations
        .downcast::<Vec<PendingOperation<T>>>()
        .expect("queued for this object type");
    container
        .object_container_at_for::<T>(position)
        .pending(&Token::new())
        .commit(&Token::new(), operations);
}
