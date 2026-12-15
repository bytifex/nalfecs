use std::marker::PhantomData;

use crate::{
    ObjectContainerIndex,
    component_view_descriptor_for_object_container::ComponentViewDescriptorForObjectContainer,
    inline_vec::InlineVec, object_container_index::ContainerId,
};

/// The object types a view covers, by ascending position, and what it locks
/// in each. The first is kept inline, like the first part of a view, so that
/// describing one object type allocates nothing.
pub(crate) type Plan = InlineVec<
    (
        ObjectContainerIndex,
        ComponentViewDescriptorForObjectContainer,
    ),
    1,
>;

/// Which components a view locks, and how, in which object types. `L` is its
/// component list (see [`ComponentList`](crate::ComponentList)), which the
/// views of it share.
///
/// Made by [`Container::view_descriptor`](crate::Container::view_descriptor)
/// for that container (and its clones). Make it once and reuse it: another
/// `Container` can use it too, but has to work out which of its object types
/// it covers each time.
pub struct ComponentViewDescriptor<L> {
    container_id: ContainerId,
    /// Whether no component is written.
    read_only: bool,
    /// Whether a change-tracked component is written: then its views take
    /// their tick when locked.
    writes_tracked: bool,
    pub(crate) view_descriptors: Plan,
    number_of_components: usize,
    _list: PhantomData<fn() -> L>,
}

impl<L> ComponentViewDescriptor<L> {
    pub(crate) fn new(
        container_id: ContainerId,
        read_only: bool,
        writes_tracked: bool,
        view_descriptors: Plan,
        number_of_components: usize,
    ) -> Self {
        Self {
            container_id,
            read_only,
            writes_tracked,
            view_descriptors,
            number_of_components,
            _list: PhantomData,
        }
    }

    /// Whether the view only reads its components.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn writes_tracked(&self) -> bool {
        self.writes_tracked
    }

    pub(crate) fn container_id(&self) -> ContainerId {
        self.container_id
    }

    /// The number of component types.
    pub fn number_of_components(&self) -> usize {
        self.number_of_components
    }

    /// The positions of the object types it covers, ascending.
    pub(crate) fn positions(&self) -> impl Iterator<Item = usize> + '_ {
        self.view_descriptors
            .iter()
            .map(|(index, _)| index.position)
    }
}
