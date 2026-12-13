use std::any::{Any, TypeId};

use parking_lot::RwLock;

use crate::{
    ComponentContainer, ObjectContainerIndex, ObjectIndex, ObjectIndexInObjectContainer,
    lock_tracking::HeldView,
};

pub enum ComponentContainerGuard<'a> {
    Immutable(parking_lot::MappedRwLockReadGuard<'a, dyn Any>),
    Mutable(parking_lot::MappedRwLockWriteGuard<'a, dyn Any>),
}

impl<'a> ComponentContainerGuard<'a> {
    pub fn immutable<T: 'static>(rwlock: &'a RwLock<T>) -> Self {
        let guard = parking_lot::RwLockReadGuard::map(rwlock.read(), |value| value as &dyn Any);
        Self::Immutable(guard)
    }

    pub fn mutable<T: 'static>(rwlock: &'a RwLock<T>) -> Self {
        let guard =
            parking_lot::RwLockWriteGuard::map(rwlock.write(), |value| value as &mut dyn Any);
        Self::Mutable(guard)
    }

    /// Like [`Self::immutable`], but returns `None` instead of waiting if the
    /// lock is held for writing.
    pub fn try_immutable<T: 'static>(rwlock: &'a RwLock<T>) -> Option<Self> {
        let guard =
            parking_lot::RwLockReadGuard::map(rwlock.try_read()?, |value| value as &dyn Any);
        Some(Self::Immutable(guard))
    }

    /// Like [`Self::mutable`], but returns `None` instead of waiting if the
    /// lock is held.
    pub fn try_mutable<T: 'static>(rwlock: &'a RwLock<T>) -> Option<Self> {
        let guard =
            parking_lot::RwLockWriteGuard::map(rwlock.try_write()?, |value| value as &mut dyn Any);
        Some(Self::Mutable(guard))
    }

    /// The returned reference borrows the guard, so it cannot outlive the lock.
    fn as_immutable<ComponentType: 'static>(&self) -> Option<&ComponentContainer<ComponentType>> {
        match self {
            ComponentContainerGuard::Immutable(guard) => guard.downcast_ref(),
            ComponentContainerGuard::Mutable(_guard) => None,
        }
    }

    /// The returned reference borrows the guard mutably, so it cannot outlive
    /// the lock and cannot be aliased.
    fn as_mutable<ComponentType: 'static>(
        &mut self,
    ) -> Option<&mut ComponentContainer<ComponentType>> {
        match self {
            ComponentContainerGuard::Immutable(_guard) => None,
            ComponentContainerGuard::Mutable(guard) => guard.downcast_mut(),
        }
    }
}

/// Holds the locks of the component containers of a single object container
/// for the duration of a view. Every reference handed out borrows from this
/// value, therefore the locks are held as long as any reference is alive.
pub struct ComponentViewIterator<'a> {
    object_container_index: Option<ObjectContainerIndex>,
    component_containers: Vec<(TypeId, ComponentContainerGuard<'a>)>,
    _held_view: HeldView,
}

impl<'a> ComponentViewIterator<'a> {
    pub fn new(component_containers: Vec<(TypeId, ComponentContainerGuard<'a>)>) -> Self {
        Self {
            object_container_index: None,
            component_containers,
            _held_view: HeldView::new(),
        }
    }

    pub fn with_object_container_index(
        mut self,
        object_container_index: ObjectContainerIndex,
    ) -> Self {
        self.object_container_index = Some(object_container_index);
        self
    }

    pub fn object_container_index(&self) -> Option<ObjectContainerIndex> {
        self.object_container_index
    }

    pub fn number_of_components(&self) -> usize {
        self.component_containers.len()
    }

    pub fn object_index(
        &self,
        object_index_in_object_container: ObjectIndexInObjectContainer,
    ) -> ObjectIndex {
        let object_container_index = self.object_container_index.expect(
            "object container index is missing; this view must come from Container::lock_view",
        );

        ObjectIndex::new(object_container_index, object_index_in_object_container)
    }

    pub fn component_container<T: 'static>(&self, index: usize) -> Option<&ComponentContainer<T>> {
        self.component_containers
            .get(index)
            .and_then(|(type_id, container)| {
                if *type_id == TypeId::of::<T>() {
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
    ) -> &ComponentContainer<T> {
        match self.component_container::<T>(index) {
            Some(container) => container,
            None => panic!(
                "Component type at index {index} is not of type `{}`",
                std::any::type_name::<T>()
            ),
        }
    }

    pub fn component_container_mut<T: 'static>(
        &mut self,
        index: usize,
    ) -> Option<&mut ComponentContainer<T>> {
        self.component_containers
            .get_mut(index)
            .and_then(|(type_id, container)| {
                if *type_id == TypeId::of::<T>() {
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
    ) -> &mut ComponentContainer<T> {
        match self.component_container_mut::<T>(index) {
            Some(container) => container,
            None => panic!(
                "Component type at index {index} is not of type `mut {}`",
                std::any::type_name::<T>()
            ),
        }
    }

    /// Splits the borrow of this value so every component container can be
    /// accessed at the same time (some of them mutably). Containers must be
    /// taken in the order of the view descriptor.
    pub fn split(&mut self) -> ComponentContainerSplitter<'_, 'a> {
        ComponentContainerSplitter {
            guards: self.component_containers.iter_mut().enumerate(),
        }
    }
}

/// Hands out disjoint borrows of the component containers held by a
/// [`ComponentViewIterator`], one per component, in view descriptor order.
pub struct ComponentContainerSplitter<'b, 'a> {
    guards: std::iter::Enumerate<std::slice::IterMut<'b, (TypeId, ComponentContainerGuard<'a>)>>,
}

impl<'b, 'a> ComponentContainerSplitter<'b, 'a> {
    #[track_caller]
    pub fn next_immutable<T: 'static>(&mut self) -> &'b ComponentContainer<T> {
        let Some((index, (type_id, guard))) = self.guards.next() else {
            panic!("the view has fewer components than requested");
        };
        let guard: &'b ComponentContainerGuard<'a> = guard;

        if *type_id == TypeId::of::<T>()
            && let Some(container) = guard.as_immutable::<T>()
        {
            return container;
        }

        panic!(
            "Component type at index {index} is not of type `{}`",
            std::any::type_name::<T>()
        )
    }

    #[track_caller]
    pub fn next_mutable<T: 'static>(&mut self) -> &'b mut ComponentContainer<T> {
        let Some((index, (type_id, guard))) = self.guards.next() else {
            panic!("the view has fewer components than requested");
        };

        if *type_id == TypeId::of::<T>()
            && let Some(container) = guard.as_mutable::<T>()
        {
            return container;
        }

        panic!(
            "Component type at index {index} is not of type `mut {}`",
            std::any::type_name::<T>()
        )
    }
}
