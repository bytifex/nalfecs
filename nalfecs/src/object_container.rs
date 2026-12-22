use std::any::{Any, TypeId};

use bytifex_utils::containers::dense_slot_map::DenseSlotMap;
use parking_lot::RecursiveRwLock;

use crate::{
    ComponentAccess, ComponentContainerId, ComponentViewDescriptorForObjectContainer,
    ComponentViewIterator, Object, ObjectIndexInObjectContainer,
};

pub(crate) type ObjectIndices = DenseSlotMap<(), ObjectIndexInObjectContainer>;

pub trait AsAny {
    fn as_any(&self) -> &dyn Any;
}

impl<T> AsAny for T
where
    T: ObjectContainer + Any,
{
    fn as_any(&self) -> &dyn Any {
        self
    }
}

pub trait ObjectContainer: Any + AsAny + Send + Sync {
    fn view_descriptor(
        &self,
        component_accesses: &[ComponentAccess],
    ) -> Option<ComponentViewDescriptorForObjectContainer>;

    fn iter_views_for(
        &self,
        desc: &ComponentViewDescriptorForObjectContainer,
    ) -> Option<ComponentViewIterator<'_>>;

    /// The indices of the stored objects.
    #[doc(hidden)]
    fn object_indices(&self) -> &RecursiveRwLock<DenseSlotMap<(), ObjectIndexInObjectContainer>>;

    /// The id of the component container that stores the components of type `component_type`,
    /// if there is one.
    #[doc(hidden)]
    fn component_container_id(&self, component_type: TypeId) -> Option<ComponentContainerId>;

    /// The component container with the given id: a `ComponentContainer<T>`, where `T` is the
    /// component type that [`component_container_id`](Self::component_container_id) returns
    /// `id` for.
    #[doc(hidden)]
    fn component_container(&self, id: ComponentContainerId) -> Option<&RecursiveRwLock<dyn Any>>;

    /// Removes the object and drops its components, if the object exists.
    ///
    /// `object_indices` must be the [`object_indices`](Self::object_indices) of this object
    /// container, locked for writing.
    #[doc(hidden)]
    fn remove_locked(
        &self,
        object_indices: &mut DenseSlotMap<(), ObjectIndexInObjectContainer>,
        index: ObjectIndexInObjectContainer,
    );
}

pub trait ObjectContainerFor<T>: ObjectContainer
where
    T: Object<Container = Self>,
    Self: Sized,
{
    fn add_object(&self, object: T) -> ObjectIndexInObjectContainer;
    fn remove_object(&self, index: ObjectIndexInObjectContainer) -> Option<T>;

    /// Stores `object` and returns its index.
    ///
    /// `object_indices` must be the [`object_indices`](ObjectContainer::object_indices) of
    /// this object container, locked for writing.
    #[doc(hidden)]
    fn add_locked(
        &self,
        object_indices: &mut DenseSlotMap<(), ObjectIndexInObjectContainer>,
        object: T,
    ) -> ObjectIndexInObjectContainer;
}
