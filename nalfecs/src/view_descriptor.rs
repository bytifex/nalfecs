use std::{any::TypeId, marker::PhantomData, sync::Arc};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentContainerId, ComponentList, ObjectContainer, ObjectContainerIndex,
    container::ObjectContainers,
};

/// The object containers of a `Container` that store every component type of the list `L`, and
/// where they store them.
///
/// Creating it looks the component types up once, so that views created from it don't have to.
pub struct ViewDescriptor<L> {
    pub(crate) object_containers: Arc<ObjectContainers>,
    pub(crate) parts: SboVec<ViewDescriptorPart, 8>,
    _component_list: PhantomData<fn() -> L>,
}

impl<L: ComponentList> ViewDescriptor<L> {
    pub(crate) fn new(object_containers: &Arc<ObjectContainers>) -> Self {
        let mut component_types = SboVec::<TypeId, 8>::new();
        L::component_types(&mut |component_type| component_types.push(component_type));

        let parts = object_containers
            .iter_with_index()
            .filter_map(|(object_container_index, object_container)| {
                ViewDescriptorPart::new(
                    object_container_index,
                    object_container.as_ref(),
                    &component_types,
                )
            })
            .collect();

        Self {
            object_containers: Arc::clone(object_containers),
            parts,
            _component_list: PhantomData,
        }
    }
}

/// Where one object container stores the component types of a list.
pub(crate) struct ViewDescriptorPart {
    pub(crate) object_container_index: ObjectContainerIndex,
    /// The component containers of the list's component types, ascending and without
    /// duplicates.
    ///
    /// Component containers of one object container are locked in ascending order of their
    /// ids, so that two threads can't wait for each other's locks.
    pub(crate) component_container_ids: SboVec<ComponentContainerId, 8>,
    /// For each component type of the list, in list order: the position of its component
    /// container in `component_container_ids`.
    pub(crate) positions_of_list_items: SboVec<usize, 8>,
}

impl ViewDescriptorPart {
    /// The component containers of the list's component types, in list order.
    pub(crate) fn component_container_ids_of_list_items(
        &self,
    ) -> impl Iterator<Item = ComponentContainerId> {
        self.positions_of_list_items
            .iter()
            .map(|position| self.component_container_ids[*position])
    }

    /// Returns `None` if `object_container` lacks one of `component_types`.
    fn new(
        object_container_index: ObjectContainerIndex,
        object_container: &dyn ObjectContainer,
        component_types: &[TypeId],
    ) -> Option<Self> {
        let ids_of_list_items = component_types
            .iter()
            .map(|component_type| object_container.component_container_id(*component_type))
            .collect::<Option<SboVec<ComponentContainerId, 8>>>()?;

        let mut component_container_ids = ids_of_list_items.clone();
        component_container_ids.sort_unstable();
        component_container_ids.dedup();

        let positions_of_list_items = ids_of_list_items
            .iter()
            .map(|id| component_container_ids.partition_point(|smaller_id| smaller_id < id))
            .collect();

        Some(Self {
            object_container_index,
            component_container_ids,
            positions_of_list_items,
        })
    }
}
