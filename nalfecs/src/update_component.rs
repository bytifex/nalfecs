use std::marker::PhantomData;

use crate::{
    ComponentContainer, ComponentContainerId, ObjectContainerIndex, ObjectIndex,
    object_container::ErasedObjects, pending::PendingOperation, tick::Tick,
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

    fn apply(&mut self, _n: usize, objects: &mut dyn ErasedObjects, tick: Tick) {
        let Some(update) = self.update.take() else {
            return;
        };
        let Some(position) = objects
            .object_indices()
            .position_of(self.index.object_index_in_object_container)
        else {
            return;
        };

        let Some(component_container) = objects
            .component_container_mut(self.component_container_id)
            .and_then(|component_container| {
                component_container.downcast_mut::<ComponentContainer<C>>()
            })
        else {
            return;
        };

        let (components, changed_at) = component_container.split_mut();
        if let Some(component) = components.get_mut(position) {
            if let Some(changed_at) = changed_at.and_then(|changed_at| changed_at.get_mut(position))
            {
                *changed_at = tick;
            }
            update(component);
        }
    }
}
