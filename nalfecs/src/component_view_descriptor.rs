use crate::{
    ObjectContainerIndex,
    component_view_descriptor_for_object_container::ComponentViewDescriptorForObjectContainer,
    object_container_index::ContainerId,
};

/// Which components a view locks, and how, in which object types.
///
/// Made by [`Container::view_descriptor`](crate::Container::view_descriptor),
/// and only usable with that container (and its clones). Make it once and
/// reuse it.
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

    /// The number of component types.
    pub fn number_of_components(&self) -> usize {
        self.number_of_components
    }
}
