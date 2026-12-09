use crate::{ComponentViewIterator, ObjectContainerIndex};

/// Holds the component container locks of every object container matching a
/// [`ComponentViewDescriptor`](crate::ComponentViewDescriptor).
///
/// Created by [`Container::lock_view`](crate::Container::lock_view). The locks
/// are released when this value is dropped, and every reference obtained
/// through it borrows from it, so references can never outlive the locks.
pub struct ComponentView<'a> {
    object_container_views: Vec<ComponentViewIterator<'a>>,
    number_of_components: usize,
}

impl<'a> ComponentView<'a> {
    pub(crate) fn new(
        object_container_views: Vec<ComponentViewIterator<'a>>,
        number_of_components: usize,
    ) -> Self {
        Self {
            object_container_views,
            number_of_components,
        }
    }

    pub fn number_of_components(&self) -> usize {
        self.number_of_components
    }

    pub fn object_container_views_mut(
        &mut self,
    ) -> std::slice::IterMut<'_, ComponentViewIterator<'a>> {
        self.object_container_views.iter_mut()
    }

    pub fn object_container_view_mut(
        &mut self,
        object_container_index: ObjectContainerIndex,
    ) -> Option<&mut ComponentViewIterator<'a>> {
        self.object_container_views
            .iter_mut()
            .find(|view| view.object_container_index() == Some(object_container_index))
    }
}
