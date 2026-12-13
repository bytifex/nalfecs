use crate::{ObjectContainerIndex, ObjectContainerView};

/// Holds the component container locks of every object container matching a
/// [`ComponentViewDescriptor`](crate::ComponentViewDescriptor).
///
/// Created by [`Container::lock_view`](crate::Container::lock_view). The locks
/// are released when this value is dropped, and every reference obtained
/// through it borrows from it, so references can never outlive the locks.
pub struct ComponentView<'a> {
    object_container_views: Vec<ObjectContainerView<'a>>,
    number_of_components: usize,
}

impl<'a> ComponentView<'a> {
    pub(crate) fn new(
        object_container_views: Vec<ObjectContainerView<'a>>,
        number_of_components: usize,
    ) -> Self {
        Self {
            object_container_views,
            number_of_components,
        }
    }

    /// The number of component types the view was made for.
    pub fn number_of_components(&self) -> usize {
        self.number_of_components
    }

    /// The view's part in each object type that has all its components.
    pub fn object_container_views_mut(
        &mut self,
    ) -> std::slice::IterMut<'_, ObjectContainerView<'a>> {
        self.object_container_views.iter_mut()
    }

    /// The view's part in one object type, if it has all the components.
    pub fn object_container_view_mut(
        &mut self,
        object_container_index: ObjectContainerIndex,
    ) -> Option<&mut ObjectContainerView<'a>> {
        self.object_container_views
            .iter_mut()
            .find(|view| view.object_container_index() == object_container_index)
    }
}
