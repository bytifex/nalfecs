use std::any::Any;

use crate::{
    Object, ObjectContainerIndex,
    object_container::{ErasedObjects, Objects},
    pending::PendingOperation,
    tick::Tick,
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

impl<T: Object + Send> PendingOperation for AddObject<T> {
    fn object_container_count(&self) -> usize {
        1
    }

    fn object_container_index(&self, _n: usize) -> ObjectContainerIndex {
        self.object_container_index
    }

    fn apply(&mut self, _n: usize, objects: &mut dyn ErasedObjects, tick: Tick) {
        let objects: &mut dyn Any = objects;
        let Some(objects) = objects.downcast_mut::<Objects<T::ComponentContainers>>() else {
            return;
        };

        if let Some(object) = self.object.take() {
            objects.add(object.into_components(), tick);
        }
    }
}
