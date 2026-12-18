use std::any::Any;

use bytifex_utils::containers::dense_slot_map::DenseSlotMap;
use parking_lot::RecursiveRwLock;

use crate::{ComponentContainer, ObjectContainerIndex, ObjectIndex, ObjectIndexInObjectContainer};

pub enum ComponentContainerGuard<'a> {
    Immutable(parking_lot::MappedRecursiveRwLockReadGuard<'a, dyn Any>),
    Mutable(parking_lot::MappedRecursiveRwLockWriteGuard<'a, dyn Any>),
}

impl<'a> ComponentContainerGuard<'a> {
    pub fn immutable<T: 'static>(rwlock: &'a RecursiveRwLock<T>) -> Self {
        // A `RecursiveRwLock` lets a thread that already reads this container open
        // another read view of it even while a writer is queued; a plain `RwLock`
        // would block behind the writer, which in turn waits for the first view.
        let guard =
            parking_lot::RecursiveRwLockReadGuard::map(rwlock.read(), |value| value as &dyn Any);
        Self::Immutable(guard)
    }

    pub fn mutable<T: 'static>(rwlock: &'a RecursiveRwLock<T>) -> Self {
        let guard = parking_lot::RecursiveRwLockWriteGuard::map(rwlock.write(), |value| {
            value as &mut dyn Any
        });
        Self::Mutable(guard)
    }

    pub(crate) fn as_immutable<ComponentType: 'static>(
        &self,
    ) -> Option<&'a ComponentContainer<ComponentType>> {
        match self {
            ComponentContainerGuard::Immutable(guard) => guard
                .downcast_ref::<ComponentContainer<ComponentType>>()
                .map(|container| unsafe {
                    std::mem::transmute::<
                        &ComponentContainer<ComponentType>,
                        &'a ComponentContainer<ComponentType>,
                    >(container)
                }),
            ComponentContainerGuard::Mutable(_guard) => None,
        }
    }

    pub(crate) fn as_mutable<ComponentType: 'static>(
        &mut self,
    ) -> Option<&'a mut ComponentContainer<ComponentType>> {
        match self {
            ComponentContainerGuard::Immutable(_guard) => None,
            ComponentContainerGuard::Mutable(guard) => guard
                .downcast_mut::<ComponentContainer<ComponentType>>()
                .map(|container| unsafe {
                    std::mem::transmute::<
                        &mut ComponentContainer<ComponentType>,
                        &'a mut ComponentContainer<ComponentType>,
                    >(container)
                }),
        }
    }
}

pub struct ComponentViewIterator<'a> {
    object_container_index: Option<ObjectContainerIndex>,
    /// The object container's slot map. Holding it keeps objects from being
    /// added or removed while the view is alive.
    object_indices:
        parking_lot::RecursiveRwLockReadGuard<'a, DenseSlotMap<(), ObjectIndexInObjectContainer>>,
    component_containers: Vec<(std::any::TypeId, ComponentContainerGuard<'a>)>,
}

impl<'a> ComponentViewIterator<'a> {
    pub fn new(
        object_indices: parking_lot::RecursiveRwLockReadGuard<
            'a,
            DenseSlotMap<(), ObjectIndexInObjectContainer>,
        >,
        component_containers: Vec<(std::any::TypeId, ComponentContainerGuard<'a>)>,
    ) -> Self {
        Self {
            object_container_index: None,
            object_indices,
            component_containers,
        }
    }

    pub fn with_object_container_index(
        mut self,
        object_container_index: ObjectContainerIndex,
    ) -> Self {
        self.object_container_index = Some(object_container_index);
        self
    }

    pub fn object_index(
        &self,
        object_index_in_object_container: ObjectIndexInObjectContainer,
    ) -> ObjectIndex {
        let object_container_index = self.object_container_index.expect(
            "object container index is missing; this iterator must come from Container::iter_component_view_iters",
        );

        ObjectIndex::new(object_container_index, object_index_in_object_container)
    }

    /// The number of objects in the view.
    pub fn len(&self) -> usize {
        self.object_indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.object_indices.is_empty()
    }

    /// The index of the object whose components are at `position` in every
    /// component container of the view.
    #[track_caller]
    pub fn object_index_at(&self, position: usize) -> ObjectIndex {
        let object_index_in_object_container = self
            .object_indices
            .index_at(position)
            .expect("position is out of range of the object container");

        self.object_index(object_index_in_object_container)
    }

    /// The position of the object's components in every component container
    /// of the view, if the object is alive.
    pub fn position_of(
        &self,
        object_index_in_object_container: ObjectIndexInObjectContainer,
    ) -> Option<usize> {
        self.object_indices
            .position_of(object_index_in_object_container)
    }

    #[track_caller]
    pub fn component_container<T: 'static>(
        &self,
        index: usize,
    ) -> Option<&'a ComponentContainer<T>> {
        self.component_containers
            .get(index)
            .and_then(|(type_id, container)| {
                if *type_id == std::any::TypeId::of::<T>() {
                    container.as_immutable::<T>()
                } else {
                    None
                }
            })
    }

    #[track_caller]
    pub fn component_container_unchecked<T: 'static>(
        &self,
        index: usize,
    ) -> &'a ComponentContainer<T> {
        match self.component_container::<T>(index) {
            Some(container) => container,
            None => panic!(
                "Component type at index {index} is not of type `{}`",
                std::any::type_name::<T>()
            ),
        }
    }

    #[track_caller]
    pub fn component_container_mut<T: 'static>(
        &mut self,
        index: usize,
    ) -> Option<&'a mut ComponentContainer<T>> {
        self.component_containers
            .get_mut(index)
            .and_then(|(type_id, container)| {
                if *type_id == std::any::TypeId::of::<T>() {
                    container.as_mutable::<T>()
                } else {
                    None
                }
            })
    }

    #[track_caller]
    pub fn component_container_mut_unchecked<T: 'static>(
        &mut self,
        index: usize,
    ) -> &'a mut ComponentContainer<T> {
        match self.component_container_mut::<T>(index) {
            Some(container) => container,
            None => panic!(
                "Component type at index {index} is not of type `mut {}`",
                std::any::type_name::<T>()
            ),
        }
    }
}
