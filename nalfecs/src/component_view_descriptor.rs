use crate::{
    ObjectContainerIndex,
    component_view_descriptor_for_object_container::ComponentViewDescriptorForObjectContainer,
    object_container_index::ContainerId,
};

/// Made by [`Container::view_descriptor`](crate::Container::view_descriptor),
/// and only usable with that container (and its clones).
pub struct ComponentViewDescriptor {
    container_id: ContainerId,
    pub(crate) view_descriptors: Vec<(
        ObjectContainerIndex,
        ComponentViewDescriptorForObjectContainer,
    )>,
    number_of_components: usize,
}

impl ComponentViewDescriptor {
    pub(crate) fn new(
        container_id: ContainerId,
        view_descriptors: Vec<(
            ObjectContainerIndex,
            ComponentViewDescriptorForObjectContainer,
        )>,
        number_of_components: usize,
    ) -> Self {
        Self {
            container_id,
            view_descriptors,
            number_of_components,
        }
    }

    pub(crate) fn container_id(&self) -> ContainerId {
        self.container_id
    }

    pub fn number_of_components(&self) -> usize {
        self.number_of_components
    }
}
