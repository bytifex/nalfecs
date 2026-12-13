use crate::{__private::Token, Container, Object, ObjectContainerFor, ObjectIndex};

/// Queues adds and removes inside a [`Container::deferred`] or
/// [`Container::deferred_async`] scope. They are applied, in the order they
/// were queued, when the scope ends.
///
/// Queuing never waits for a component lock, so it can be used while
/// iterating a view. A `Deferred` only exists inside its scope and cannot be
/// moved out of it, so its operations are always applied.
pub struct Deferred<'c> {
    container: &'c Container,
}

impl<'c> Deferred<'c> {
    pub(crate) fn new(container: &'c Container) -> Self {
        Self { container }
    }

    /// Queues `object` to be added and returns its index right away. The
    /// object becomes visible to views when the scope ends. Returns `None`
    /// (dropping the object) if the container has no object container for
    /// `T`.
    #[must_use]
    pub fn add<T>(&self, object: T) -> Option<ObjectIndex>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let (object_container_index, object_container) =
            self.container.typed_object_container::<T>()?;
        Some(ObjectIndex::new(
            object_container_index,
            object_container.add_object_deferred(&Token::new(), object),
        ))
    }

    /// Queues the removal of the object at `index`, which may also be an
    /// object queued by [`Deferred::add`] and not applied yet. Returns `false`
    /// (and queues nothing) if `index` is not such an object of type `T`.
    pub fn remove<T>(&self, index: ObjectIndex) -> bool
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        self.container
            .typed_object_container_of::<T>(index)
            .is_some_and(|object_container| {
                object_container
                    .remove_object_deferred(&Token::new(), index.object_index_in_object_container)
            })
    }
}
