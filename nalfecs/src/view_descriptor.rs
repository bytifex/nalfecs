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
    /// The component container of each component type of the list, in list order.
    pub(crate) component_container_ids: SboVec<ComponentContainerId, 8>,
}

impl ViewDescriptorPart {
    /// Returns `None` if `object_container` lacks one of `component_types`.
    fn new(
        object_container_index: ObjectContainerIndex,
        object_container: &dyn ObjectContainer,
        component_types: &[TypeId],
    ) -> Option<Self> {
        let component_container_ids = component_types
            .iter()
            .map(|component_type| object_container.component_container_id(*component_type))
            .collect::<Option<_>>()?;

        Some(Self {
            object_container_index,
            component_container_ids,
        })
    }
}
