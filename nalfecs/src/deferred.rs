use std::any::Any;

use parking_lot::Mutex;

use crate::{
    __private::{PendingOperation, Token},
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
    /// The operations queued in this scope, by object container position.
    local: Mutex<Vec<Option<LocalOperations>>>,
}

/// The operations a scope queued for one object container.
struct LocalOperations {
    /// A `Vec<PendingOperation<T>>`, for the object type `T` of the container.
    operations: Box<dyn Any + Send>,
    /// Appends them to the container's queue: [`commit::<T>`].
    commit: fn(&Container, Box<dyn Any + Send>),
}

impl<'c> Deferred<'c> {
    pub(crate) fn new(container: &'c Container) -> Self {
        Self {
            container,
            local: Mutex::new(Vec::new()),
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
            index.object_container_index.position,
            PendingOperation::<T>::Remove(index_in_object_container),
        );
        true
    }

    fn queue<T>(&self, position: usize, operation: PendingOperation<T>)
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let mut local = self.local.lock();
        if local.len() <= position {
            local.resize_with(position + 1, || None);
        }
        local[position]
            .get_or_insert_with(|| LocalOperations {
                operations: Box::new(Vec::<PendingOperation<T>>::new()),
                commit: commit::<T>,
            })
            .operations
            .downcast_mut::<Vec<PendingOperation<T>>>()
            .expect("an object container stores one object type")
            .push(operation);
    }
}

/// Commits the scope's operations, so the next access applies them. Only
/// appends to the object containers' queues, which never waits for a
/// component lock and cannot panic.
impl Drop for Deferred<'_> {
    fn drop(&mut self) {
        for local in self.local.get_mut().drain(..).flatten() {
            (local.commit)(self.container, local.operations);
        }
    }
}

fn commit<T>(container: &Container, operations: Box<dyn Any + Send>)
where
    T: Object + 'static,
    T::Container: ObjectContainerFor<T>,
{
    let mut operations = operations
        .downcast::<Vec<PendingOperation<T>>>()
        .expect("queued for this object type");
    let (_, object_container) = container
        .object_container_for::<T>()
        .expect("queued for an object container of this container");
    object_container
        .pending(&Token::new())
        .commit(&Token::new(), &mut operations);
}
