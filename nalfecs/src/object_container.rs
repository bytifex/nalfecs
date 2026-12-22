use std::any::{Any, TypeId};

use bytifex_utils::containers::{dense_slot_map::DenseSlotMap, sbo_vec::SboVec};
use parking_lot::RecursiveRwLock;

use crate::{
    ComponentContainerId, ComponentContainers, Object, ObjectIndexInObjectContainer, tick::Tick,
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

/// The objects of one object type: their indices, and their components in the component
/// containers `C`.
///
/// The components of an object are at the position of its index in `object_indices`.
#[derive(Default)]
pub struct Objects<C> {
    object_indices: ObjectIndices,
    component_containers: C,
}

impl<C: ComponentContainers> Objects<C> {
    /// Stores an object, given as its components, and returns its index. The components
    /// count as changed at `tick`.
    pub(crate) fn add(
        &mut self,
        components: C::Components,
        tick: Tick,
    ) -> ObjectIndexInObjectContainer {
        let index = self.object_indices.insert(());
        self.component_containers.push(components, tick);

        index
    }
}

/// [`Objects`] without the types of their components.
pub trait ErasedObjects: Any + Send + Sync {
    fn object_indices(&self) -> &ObjectIndices;

    /// The component container with the given id, which is a `ComponentContainer<T>`.
    fn component_container(&self, id: ComponentContainerId) -> Option<&dyn Any>;

    /// The component container with the given id, which is a `ComponentContainer<T>`.
    fn component_container_mut(&mut self, id: ComponentContainerId) -> Option<&mut dyn Any>;

    /// The object indices, and every component container in the order of their ids.
    fn split_mut(&mut self) -> (&ObjectIndices, SboVec<Option<&mut dyn Any>, 16>);

    /// Removes the object and drops its components, if the object exists.
    fn remove(&mut self, index: ObjectIndexInObjectContainer);

    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<C: ComponentContainers> ErasedObjects for Objects<C> {
    fn object_indices(&self) -> &ObjectIndices {
        &self.object_indices
    }

    fn component_container(&self, id: ComponentContainerId) -> Option<&dyn Any> {
        self.component_containers.get(id)
    }

    fn component_container_mut(&mut self, id: ComponentContainerId) -> Option<&mut dyn Any> {
        self.component_containers.get_mut(id)
    }

    fn split_mut(&mut self) -> (&ObjectIndices, SboVec<Option<&mut dyn Any>, 16>) {
        let mut component_containers = SboVec::new();
        self.component_containers.all_mut(&mut component_containers);

        (&self.object_indices, component_containers)
    }

    fn remove(&mut self, index: ObjectIndexInObjectContainer) {
        if let Some((position, ())) = self.object_indices.remove_with_position(index) {
            // Every component is taken out before any of them is dropped, so that a `Drop`
            // that panics leaves the component containers in step with each other.
            let _removed_components = self.component_containers.swap_remove(position);
        }
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Stores the objects of one object type.
pub trait ObjectContainer: Any + AsAny + Send + Sync {
    /// The stored objects. The lock is the lock of the object type.
    #[doc(hidden)]
    fn objects(&self) -> &RecursiveRwLock<dyn ErasedObjects>;

    /// The id of the component container that stores the components of type `component_type`,
    /// if there is one.
    #[doc(hidden)]
    fn component_container_id(&self, component_type: TypeId) -> Option<ComponentContainerId>;
}

/// Stores the objects of type `T`.
pub struct ObjectContainerOf<T: Object> {
    pub(crate) objects: RecursiveRwLock<Objects<T::ComponentContainers>>,
}

impl<T: Object> Default for ObjectContainerOf<T> {
    fn default() -> Self {
        let mut objects = Objects::<T::ComponentContainers>::default();
        for id in T::TRACKED_COMPONENT_CONTAINERS {
            objects.component_containers.track(*id);
        }

        Self {
            objects: RecursiveRwLock::new(objects),
        }
    }
}

impl<T: Object> ObjectContainer for ObjectContainerOf<T> {
    fn objects(&self) -> &RecursiveRwLock<dyn ErasedObjects> {
        &self.objects
    }

    fn component_container_id(&self, component_type: TypeId) -> Option<ComponentContainerId> {
        T::ComponentContainers::id_of(component_type, 0)
    }
}
