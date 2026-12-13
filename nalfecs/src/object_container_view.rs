use std::any::Any;

use parking_lot::{MappedRwLockReadGuard, MappedRwLockWriteGuard, RwLock};

use crate::{
    __private::{self, ComponentAccessType, LockMode, ObjectPositions},
    ComponentContainer, ObjectContainerIndex, ObjectIndex, ObjectIndexInObjectContainer,
    lock_tracking::HeldView,
};

/// A locked component container, of any component type.
pub enum ComponentContainerGuard<'a> {
    Immutable(MappedRwLockReadGuard<'a, dyn Any>),
    Mutable(MappedRwLockWriteGuard<'a, dyn Any>),
}

impl<'a> ComponentContainerGuard<'a> {
    /// `None` only if `mode` is [`LockMode::Try`] and the lock is held.
    pub fn lock<T: 'static>(
        lock: &'a RwLock<T>,
        access: ComponentAccessType,
        mode: LockMode,
    ) -> Option<Self> {
        Some(match access {
            ComponentAccessType::Immutable => Self::Immutable(parking_lot::RwLockReadGuard::map(
                __private::read(lock, mode)?,
                |container| container as &dyn Any,
            )),
            ComponentAccessType::Mutable => Self::Mutable(parking_lot::RwLockWriteGuard::map(
                __private::write(lock, mode)?,
                |container| container as &mut dyn Any,
            )),
        })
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
///
/// The components are stored densely: position `i` of every component
/// container belongs to the object `object_indices()[i]`.
pub struct ObjectContainerView<'a> {
    object_container_index: ObjectContainerIndex,
    /// Shared lock on where the objects are stored. Held for the whole view:
    /// applying queued operations needs it exclusively.
    objects: parking_lot::RwLockReadGuard<'a, ObjectPositions>,
    component_containers: Vec<ComponentContainerGuard<'a>>,
    _held_view: HeldView,
}

impl<'a> ObjectContainerView<'a> {
    pub(crate) fn new(
        object_container_index: ObjectContainerIndex,
        objects: parking_lot::RwLockReadGuard<'a, ObjectPositions>,
        component_containers: Vec<ComponentContainerGuard<'a>>,
    ) -> Self {
        Self {
            object_container_index,
            objects,
            component_containers,
            _held_view: HeldView::new(),
        }
    }

    pub fn object_container_index(&self) -> ObjectContainerIndex {
        self.object_container_index
    }

    pub fn number_of_components(&self) -> usize {
        self.component_containers.len()
    }

    /// The number of objects.
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// The object at each position of the component containers.
    pub fn object_indices(&self) -> &[ObjectIndexInObjectContainer] {
        self.objects.indices()
    }

    /// The position of the object at `index` in the component containers, if
    /// the object exists.
    pub fn position_of(&self, index: ObjectIndexInObjectContainer) -> Option<usize> {
        self.objects.position_of(index)
    }

    pub fn object_index(
        &self,
        object_index_in_object_container: ObjectIndexInObjectContainer,
    ) -> ObjectIndex {
        ObjectIndex::new(
            self.object_container_index,
            object_index_in_object_container,
        )
    }

    pub fn component_container<T: 'static>(&self, index: usize) -> Option<&ComponentContainer<T>> {
        self.component_containers.get(index)?.as_immutable()
    }

    #[track_caller]
    pub fn component_container_unchecked<T: 'static>(
        &self,
        index: usize,
    ) -> &ComponentContainer<T> {
        self.component_container(index)
            .unwrap_or_else(|| wrong_component_type::<T>(index, false))
    }

    pub fn component_container_mut<T: 'static>(
        &mut self,
        index: usize,
    ) -> Option<&mut ComponentContainer<T>> {
        self.component_containers.get_mut(index)?.as_mutable()
    }

    #[track_caller]
    pub fn component_container_mut_unchecked<T: 'static>(
        &mut self,
        index: usize,
    ) -> &mut ComponentContainer<T> {
        self.component_container_mut(index)
            .unwrap_or_else(|| wrong_component_type::<T>(index, true))
    }

    /// Splits the borrow of this value so every component container can be
    /// accessed at the same time (some of them mutably). Containers must be
    /// taken in the order of the view descriptor.
    pub fn split(&mut self) -> ComponentContainerSplitter<'_, 'a> {
        ComponentContainerSplitter {
            objects: &self.objects,
            guards: self.component_containers.iter_mut().enumerate(),
        }
    }
}

/// Hands out disjoint borrows of the component containers held by a
/// [`ObjectContainerView`], one per component, in view descriptor order.
pub struct ComponentContainerSplitter<'b, 'a> {
    objects: &'b ObjectPositions,
    guards: std::iter::Enumerate<std::slice::IterMut<'b, ComponentContainerGuard<'a>>>,
}

impl<'b, 'a> ComponentContainerSplitter<'b, 'a> {
    /// See [`ObjectContainerView::object_indices`].
    pub fn object_indices(&self) -> &'b [ObjectIndexInObjectContainer] {
        self.objects.indices()
    }

    /// See [`ObjectContainerView::position_of`].
    pub fn position_of(&self, index: ObjectIndexInObjectContainer) -> Option<usize> {
        self.objects.position_of(index)
    }

    #[track_caller]
    pub fn next_immutable<T: 'static>(&mut self) -> &'b ComponentContainer<T> {
        let Some((index, guard)) = self.guards.next() else {
            panic!("the view has fewer components than requested");
        };
        let guard: &'b ComponentContainerGuard<'a> = guard;
        guard
            .as_immutable()
            .unwrap_or_else(|| wrong_component_type::<T>(index, false))
    }

    #[track_caller]
    pub fn next_mutable<T: 'static>(&mut self) -> &'b mut ComponentContainer<T> {
        let Some((index, guard)) = self.guards.next() else {
            panic!("the view has fewer components than requested");
        };

        guard
            .as_mutable()
            .unwrap_or_else(|| wrong_component_type::<T>(index, true))
    }
}

#[track_caller]
fn wrong_component_type<T>(index: usize, mutable: bool) -> ! {
    let access = if mutable { "mut " } else { "" };
    panic!(
        "Component type at index {index} is not of type `{access}{}`",
        std::any::type_name::<T>()
    )
}
