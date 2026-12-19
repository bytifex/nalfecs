use std::marker::PhantomData;

use crate::{
    ComponentContainer, ComponentContainerId, ObjectContainer, ObjectContainerIndex, ObjectIndex,
    object_container::ObjectIndices, pending::PendingOperation,
};

/// Calls a closure with one component of an object, if the object exists.
pub(crate) struct UpdateComponent<C, F> {
    index: ObjectIndex,
    component_container_id: ComponentContainerId,
    /// `None` once it was called.
    update: Option<F>,
    _component: PhantomData<fn(&mut C)>,
}

impl<C, F> UpdateComponent<C, F> {
    /// `component_container_id` names the component container of `C` in the object container
    /// of `index`.
    pub(crate) fn new(
        index: ObjectIndex,
        component_container_id: ComponentContainerId,
        update: F,
    ) -> Self {
        Self {
            index,
            component_container_id,
            update: Some(update),
            _component: PhantomData,
        }
    }
}

impl<C: 'static, F: FnOnce(&mut C) + Send> PendingOperation for UpdateComponent<C, F> {
    fn object_container_count(&self) -> usize {
        1
    }

    fn object_container_index(&self, _n: usize) -> ObjectContainerIndex {
        self.index.object_container_index
    }

    fn apply(
        &mut self,
        _n: usize,
        object_container: &dyn ObjectContainer,
        object_indices: &mut ObjectIndices,
    ) {
        let Some(update) = self.update.take() else {
            return;
        };
        let Some(position) =
            object_indices.position_of(self.index.object_index_in_object_container)
        else {
            return;
        };
        let Some(component_container) =
            object_container.component_container(self.component_container_id)
        else {
            return;
        };

        let mut component_container = component_container.write();
        let component = component_container
            .downcast_mut::<ComponentContainer<C>>()
            .and_then(|component_container| component_container.get_mut(position));
        if let Some(component) = component {
            update(component);
        }
    }
}
