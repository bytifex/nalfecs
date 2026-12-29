use std::{
    any::{Any, TypeId},
    sync::Arc,
};

use bytifex_utils::containers::{dense_slot_map::DenseSlotMap, sbo_vec::SboVec};
use parking_lot::RwLock;

use crate::{
    ComponentContainerId, ComponentContainers, InObjectContainer, Object,
    ObjectIndexInObjectContainer,
    removals::{ErasedObject, RemovalSubscribers},
    tick::Tick,
};

pub(crate) type ObjectIndices = DenseSlotMap<(), InObjectContainer>;

/// The objects of one object type: their indices, and their components in the component
/// containers `C`.
///
/// The components of an object are at the position of its index in `object_indices`.
pub(crate) struct Objects<C: ComponentContainers> {
    object_indices: ObjectIndices,
    /// The index of the object at each position: what `object_indices` knows, the other way
    /// round, as a slice that loops over the objects can read.
    indices_by_position: Vec<ObjectIndexInObjectContainer>,
    /// For the object at each position the tick it was added at, if the object type records
    /// that: it does if it tracks the changes of a component.
    added_at: Option<Vec<Tick>>,
    component_containers: C,
    /// Who is told about each object that is removed. Shared, so that subscribing needs no
    /// lock of the objects.
    removal_subscribers: Arc<RemovalSubscribers>,
    /// Puts a removed object together from its components, as its object type.
    into_removed: fn(C::Components) -> Arc<dyn ErasedObject>,
}

impl<C: ComponentContainers> Objects<C> {
    /// No objects. `into_removed` puts an object together from its components, as the object
    /// type that these are the objects of.
    fn new(into_removed: fn(C::Components) -> Arc<dyn ErasedObject>) -> Self {
        Self {
            object_indices: ObjectIndices::default(),
            indices_by_position: Vec::new(),
            added_at: None,
            component_containers: C::default(),
            removal_subscribers: Arc::default(),
            into_removed,
        }
    }

    /// Stores an object, given as its components, and returns its index. The components
    /// count as changed at `tick`.
    pub(crate) fn add(
        &mut self,
        components: C::Components,
        tick: Tick,
    ) -> ObjectIndexInObjectContainer {
        let index = self.object_indices.insert(());
        self.indices_by_position.push(index);
        if let Some(added_at) = &mut self.added_at {
            added_at.push(tick);
        }
        self.component_containers.push(components, tick);

        index
    }

    /// The component containers, each with the components of the objects in the order of
    /// their positions.
    #[cfg(feature = "serde")]
    pub(crate) fn component_containers(&self) -> &C {
        &self.component_containers
    }

    /// Removes every object, as [`remove`](ErasedObjects::remove) does, and stores in their
    /// place the objects that `object_indices` has the indices of. They count as added at
    /// `tick`.
    ///
    /// `store_components` is called with the component containers, which are empty then. It
    /// must store the components of every new object at the position of the object's index in
    /// `object_indices`.
    #[cfg(feature = "serde")]
    pub(crate) fn replace(
        &mut self,
        object_indices: ObjectIndices,
        tick: Tick,
        store_components: impl FnOnce(&mut C),
    ) {
        // From the last one, so that no object is moved into the place of a removed one.
        while let Some(index) = self.indices_by_position.last().copied() {
            self.remove(index);
        }

        self.indices_by_position
            .extend(object_indices.iter_with_index().map(|(index, ())| index));
        if let Some(added_at) = &mut self.added_at {
            added_at.resize(object_indices.len(), tick);
        }
        self.object_indices = object_indices;
        store_components(&mut self.component_containers);
    }

    /// Makes room for `additional` more objects, as far as the room is this type's to make:
    /// the slot map of the indices grows by itself.
    pub(crate) fn reserve(&mut self, additional: usize) {
        self.indices_by_position.reserve(additional);
        if let Some(added_at) = &mut self.added_at {
            added_at.reserve(additional);
        }
        self.component_containers.reserve(additional);
    }
}

/// [`Objects`] without the types of their components.
pub(crate) trait ErasedObjects: Any + Send + Sync {
    fn object_indices(&self) -> &ObjectIndices;

    /// The index of the object at each position.
    fn indices_by_position(&self) -> &[ObjectIndexInObjectContainer];

    /// For the object at each position the tick it was added at, if the object type records
    /// that.
    fn added_at(&self) -> Option<&[Tick]>;

    /// The component container with the given id, which is a `ComponentContainer<T>`.
    fn component_container(&self, id: ComponentContainerId) -> Option<&dyn Any>;

    /// The component container with the given id, which is a `ComponentContainer<T>`.
    fn component_container_mut(&mut self, id: ComponentContainerId) -> Option<&mut dyn Any>;

    /// The index of the object at each position, and every component container in the order
    /// of their ids.
    fn split_mut(
        &mut self,
    ) -> (
        &[ObjectIndexInObjectContainer],
        SboVec<Option<&mut dyn Any>, 16>,
    );

    /// Removes the object, if it exists. It goes to the subscribers to the removals of the
    /// object type, and is dropped if there is none.
    fn remove(&mut self, index: ObjectIndexInObjectContainer);
}

impl<C: ComponentContainers> ErasedObjects for Objects<C> {
    fn object_indices(&self) -> &ObjectIndices {
        &self.object_indices
    }

    fn indices_by_position(&self) -> &[ObjectIndexInObjectContainer] {
        &self.indices_by_position
    }

    fn added_at(&self) -> Option<&[Tick]> {
        self.added_at.as_deref()
    }

    fn component_container(&self, id: ComponentContainerId) -> Option<&dyn Any> {
        self.component_containers.get(id)
    }

    fn component_container_mut(&mut self, id: ComponentContainerId) -> Option<&mut dyn Any> {
        self.component_containers.get_mut(id)
    }

    fn split_mut(
        &mut self,
    ) -> (
        &[ObjectIndexInObjectContainer],
        SboVec<Option<&mut dyn Any>, 16>,
    ) {
        let mut component_containers = SboVec::new();
        self.component_containers.all_mut(&mut component_containers);

        (&self.indices_by_position, component_containers)
    }

    fn remove(&mut self, index: ObjectIndexInObjectContainer) {
        if let Some((position, ())) = self.object_indices.remove_with_position(index) {
            self.indices_by_position.swap_remove(position);
            if let Some(added_at) = &mut self.added_at {
                added_at.swap_remove(position);
            }
            // Every component is taken out before any of them is dropped, so that a `Drop`
            // that panics leaves the component containers in step with each other.
            let removed_components = self.component_containers.swap_remove(position);

            if self.removal_subscribers.any() {
                let object = (self.into_removed)(removed_components);
                self.removal_subscribers.publish(index, object);
            }
        }
    }
}

/// Stores the objects of one object type.
pub(crate) trait ObjectContainer: Any + Send + Sync {
    /// The stored objects. The lock is the lock of the object type.
    ///
    /// A thread that waits to write keeps new readers out, so readers don't starve it. That
    /// makes a second read lock of a thread that holds one a deadlock, when a writer waits in
    /// between: a thread must not lock it for reading while it holds it locked.
    fn objects(&self) -> &RwLock<dyn ErasedObjects>;

    /// The id of the component container that stores the components of type `component_type`,
    /// if there is one.
    fn component_container_id(&self, component_type: TypeId) -> Option<ComponentContainerId>;

    /// The subscribers to the removals of the stored objects.
    fn removal_subscribers(&self) -> &RemovalSubscribers;
}

/// Stores the objects of type `T`.
pub(crate) struct ObjectContainerOf<T: Object> {
    pub(crate) objects: RwLock<Objects<T::ComponentContainers>>,
    /// The subscribers that `objects` tell about removals.
    pub(crate) removal_subscribers: Arc<RemovalSubscribers>,
}

impl<T: Object> Default for ObjectContainerOf<T> {
    fn default() -> Self {
        let mut objects = Objects::<T::ComponentContainers>::new(|components| {
            Arc::new(T::from_components(components))
        });
        for id in T::TRACKED_COMPONENT_CONTAINERS {
            objects.component_containers.track(*id);
        }
        // Such an object type gets a tick for every object it stores, which is all that
        // recording it needs.
        if !T::TRACKED_COMPONENT_CONTAINERS.is_empty() {
            objects.added_at = Some(Vec::new());
        }

        Self {
            removal_subscribers: Arc::clone(&objects.removal_subscribers),
            objects: RwLock::new(objects),
        }
    }
}

impl<T: Object> ObjectContainer for ObjectContainerOf<T> {
    fn objects(&self) -> &RwLock<dyn ErasedObjects> {
        &self.objects
    }

    fn component_container_id(&self, component_type: TypeId) -> Option<ComponentContainerId> {
        T::ComponentContainers::id_of(component_type, 0)
    }

    fn removal_subscribers(&self) -> &RemovalSubscribers {
        &self.removal_subscribers
    }
}
