use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
};

use parking_lot::Mutex;

use crate::{
    __private::{LockMode, PendingOperation, Token},
    Container, Object, ObjectContainerFor, ObjectIndex,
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

/// The operations of a scope, one entry per object container it changes.
/// Most scopes change one, which is kept inline: that scope allocates
/// nothing.
#[derive(Default)]
struct Local {
    first: Option<LocalOperations>,
    others: Vec<LocalOperations>,
}

impl Local {
    /// The entry of the object container at `position`, made with `new` if
    /// there is none yet.
    fn entry(
        &mut self,
        position: usize,
        new: impl FnOnce() -> LocalOperations,
    ) -> &mut LocalOperations {
        let Some(first) = &self.first else {
            return self.first.insert(new());
        };
        if first.position == position {
            return self.first.as_mut().expect("checked above");
        }
        match self
            .others
            .iter()
            .position(|local| local.position == position)
        {
            Some(found) => &mut self.others[found],
            None => {
                self.others.push(new());
                self.others.last_mut().expect("just pushed")
            }
        }
    }

    /// Takes every entry, in the order they were made.
    fn take_all(&mut self) -> impl Iterator<Item = LocalOperations> + '_ {
        self.first.take().into_iter().chain(self.others.drain(..))
    }
}

/// The operations a scope queued for one object container.
struct LocalOperations {
    /// The object container's position in the `Container`.
    position: usize,
    /// A `Vec<PendingOperation<T>>`, for the object type `T` of the
    /// container, borrowed from its queue.
    operations: Box<dyn Any + Send>,
    /// Appends them to the queue of the object container at a position:
    /// [`commit::<T>`].
    commit: fn(&Container, usize, Box<dyn Any + Send>),
}

impl<'c> Deferred<'c> {
    pub(crate) fn new(container: &'c Container) -> Self {
        Self {
            container,
            local: Mutex::new(Local::default()),
        }
    }

    /// Queues `object` to be added and returns its index right away. The
    /// object becomes visible to views once the scope has ended and its
    /// operations are applied. Returns `None` (dropping the object) if the
    /// container has no object container for `T`.
    #[must_use]
    pub fn add<T>(&self, object: T) -> Option<ObjectIndex>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let (object_container_index, object_container) =
            self.container.object_container_for::<T>()?;
        let index = object_container
            .indices(&Token::new())
            .reserve(&Token::new());
        self.queue(
            object_container,
            object_container_index.position,
            PendingOperation::Add(index, object),
        );
        Some(ObjectIndex::new(object_container_index, index))
    }

    /// Queues the removal of the object at `index`, which may also be an
    /// object queued by [`Deferred::add`] and not applied yet, in this scope
    /// or another one. Returns `false` (and queues nothing) if `index` is not
    /// such an object of type `T`.
    pub fn remove<T>(&self, index: ObjectIndex) -> bool
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let Some(object_container) = self.container.object_container_of::<T>(index) else {
            return false;
        };
        let index_in_object_container = index.object_index_in_object_container;
        if !object_container
            .indices(&Token::new())
            .is_in_use(index_in_object_container)
        {
            return false;
        }
        self.queue(
            object_container,
            index.object_container_index.position,
            PendingOperation::<T>::Remove(index_in_object_container),
        );
        true
    }

    fn queue<T>(
        &self,
        object_container: &T::Container,
        position: usize,
        operation: PendingOperation<T>,
    ) where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        self.local
            .lock()
            .entry(position, || LocalOperations {
                position,
                operations: object_container
                    .pending(&Token::new())
                    .buffer(&Token::new()),
                commit: commit::<T>,
            })
            .operations
            .downcast_mut::<Vec<PendingOperation<T>>>()
            .expect("an object container stores one object type")
            .push(operation);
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
        for local in self.local.get_mut().take_all() {
            (local.commit)(container, local.position, local.operations);
            let try_apply = || {
                container.object_container_at(local.position).apply_pending(
                    &Token::new(),
                    LockMode::Try,
                    container.change_ticks(),
                )
            };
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
        for local in self.local.get_mut().take_all() {
            (local.commit)(container, local.position, local.operations);
        }
    }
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
