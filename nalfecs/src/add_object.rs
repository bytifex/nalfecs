use crate::{
    Object, ObjectContainer, ObjectContainerFor, ObjectContainerIndex,
    object_container::ObjectIndices, pending::PendingOperation,
};

/// Stores an object.
pub(crate) struct AddObject<T> {
    object_container_index: ObjectContainerIndex,
    /// `None` once it is stored.
    object: Option<T>,
}

impl<T> AddObject<T> {
    /// `object_container_index` names the object container that stores objects of type `T`.
    pub(crate) fn new(object_container_index: ObjectContainerIndex, object: T) -> Self {
        Self {
            object_container_index,
            object: Some(object),
        }
    }
}

impl<T> PendingOperation for AddObject<T>
where
    T: Object + Send + 'static,
    T::Container: ObjectContainerFor<T>,
{
    fn object_container_count(&self) -> usize {
        1
    }

    fn object_container_index(&self, _n: usize) -> ObjectContainerIndex {
        self.object_container_index
    }

    fn apply(
        &mut self,
        _n: usize,
        object_container: &dyn ObjectContainer,
        object_indices: &mut ObjectIndices,
    ) {
        let Some(object_container) = object_container.as_any().downcast_ref::<T::Container>()
        else {
            return;
        };

        if let Some(object) = self.object.take() {
            object_container.add_locked(object_indices, object);
        }
    }
}
