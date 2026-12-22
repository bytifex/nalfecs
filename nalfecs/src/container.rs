use std::{any::TypeId, collections::HashMap, sync::Arc};

use bytifex_utils::containers::dense_slot_map::DenseSlotMap;

use crate::{
    ComponentList, ComponentTypes, ContainerBuilder, Covers, Object, ObjectContainer,
    ObjectContainerIndex, ObjectContainerOf, ObjectIndex, UnknownObjectType, View, ViewDescriptor,
    WouldBlock,
    add_object::AddObject,
    bulk_update::BulkUpdate,
    gate::Gate,
    lock_scope,
    pending::{PendingQueue, RemoveObject},
    view::WhenLocked,
    view_descriptor::ViewDescriptorPart,
};

pub(crate) type ObjectContainers = DenseSlotMap<Box<dyn ObjectContainer>, ObjectContainerIndex>;

#[derive(Clone)]
pub struct Container {
    object_containers: Arc<DenseSlotMap<Box<dyn ObjectContainer>, ObjectContainerIndex>>,
    object_container_indices_by_type: Arc<HashMap<TypeId, ObjectContainerIndex>>,
    pending: Arc<PendingQueue>,
    gate: Arc<Gate>,
}

impl Container {
    /// A builder for a container, which is given the object types that the container stores.
    pub fn builder() -> ContainerBuilder {
        ContainerBuilder::default()
    }

    /// A container that stores objects in `object_containers`, which must be of different
    /// types.
    pub(crate) fn new(
        object_containers: impl IntoIterator<Item = Box<dyn ObjectContainer>>,
    ) -> Self {
        let mut stored_object_containers = DenseSlotMap::default();
        let mut object_container_indices_by_type = HashMap::new();

        for object_container in object_containers {
            let object_container_type = object_container.as_any().type_id();
            let object_container_index = stored_object_containers.insert(object_container);
            object_container_indices_by_type.insert(object_container_type, object_container_index);
        }

        Container {
            object_containers: Arc::new(stored_object_containers),
            object_container_indices_by_type: Arc::new(object_container_indices_by_type),
            pending: Arc::default(),
            gate: Arc::default(),
        }
    }

    /// Creates a view descriptor for a list of component types, e.g.
    /// `component_types!(Position, Health)`.
    pub fn view_descriptor<L: ComponentList>(
        &self,
        _component_types: ComponentTypes<L>,
    ) -> ViewDescriptor<L> {
        ViewDescriptor::new(&self.object_containers)
    }

    /// Locks the components of `descriptor` for reading, and waits for the locks if it has to.
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container.
    #[track_caller]
    pub fn view<'a, L: ComponentList>(&'a self, descriptor: &'a ViewDescriptor<L>) -> View<'a, L> {
        match self.lock_view(descriptor, WhenLocked::Wait) {
            Ok(view) => view,
            Err(WouldBlock) => unreachable!("waiting for a lock doesn't fail"),
        }
    }

    /// Like [`view`](Self::view), but fails instead of waiting for a lock.
    #[track_caller]
    pub fn try_view<'a, L: ComponentList>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
    ) -> Result<View<'a, L>, WouldBlock> {
        self.lock_view(descriptor, WhenLocked::GiveUp)
    }

    /// Like [`view`](Self::view), but only of the objects of type `T`.
    ///
    /// It compiles only if `T` has every component that the list requires. The view is empty
    /// if the container wasn't built to store objects of type `T`.
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container.
    #[track_caller]
    pub fn view_on<'a, T: Object, L: Covers<T>>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
    ) -> View<'a, L> {
        match self.lock_view_on::<T, L>(descriptor, WhenLocked::Wait) {
            Ok(view) => view,
            Err(WouldBlock) => unreachable!("waiting for a lock doesn't fail"),
        }
    }

    /// Like [`view_on`](Self::view_on), but fails instead of waiting for a lock.
    #[track_caller]
    pub fn try_view_on<'a, T: Object, L: Covers<T>>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
    ) -> Result<View<'a, L>, WouldBlock> {
        self.lock_view_on::<T, L>(descriptor, WhenLocked::GiveUp)
    }

    #[track_caller]
    fn lock_view<'a, L: ComponentList>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
        when_locked: WhenLocked,
    ) -> Result<View<'a, L>, WouldBlock> {
        self.lock_view_parts(descriptor, descriptor.parts.iter(), when_locked)
    }

    #[track_caller]
    fn lock_view_on<'a, T: Object, L: ComponentList>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
        when_locked: WhenLocked,
    ) -> Result<View<'a, L>, WouldBlock> {
        let object_container_index = self
            .object_container_of::<T>()
            .map(|(object_container_index, _object_container)| object_container_index);
        let parts = descriptor
            .parts
            .iter()
            .filter(|part| Some(part.object_container_index) == object_container_index);

        self.lock_view_parts(descriptor, parts, when_locked)
    }

    /// Locks `parts`, which are parts of `descriptor`.
    #[track_caller]
    fn lock_view_parts<'a, L: ComponentList>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
        parts: impl Iterator<Item = &'a ViewDescriptorPart>,
        when_locked: WhenLocked,
    ) -> Result<View<'a, L>, WouldBlock> {
        assert!(
            Arc::ptr_eq(&self.object_containers, &descriptor.object_containers),
            "the view descriptor was created by another container"
        );

        View::lock(
            &self.object_containers,
            &self.gate,
            &self.pending,
            parts,
            when_locked,
        )
    }

    /// Stores `object` and returns its index. It waits until no view of the object's type is
    /// left.
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    ///
    /// # Panics
    ///
    /// If the current thread holds a view or is applying queued operations. Use
    /// [`try_add_later`](Self::try_add_later) there.
    #[track_caller]
    pub fn try_add<T: Object>(&self, object: T) -> Result<ObjectIndex, UnknownObjectType<T>> {
        lock_scope::assert_holds_no_lock("`try_add` can't be called", "use `try_add_later` there");

        let Some((object_container_index, object_container)) = self.object_container_of::<T>()
        else {
            return Err(UnknownObjectType { object });
        };

        let mut objects = self.gate.write(&object_container.objects);
        // Without tracked components, nothing records the tick.
        let tick = if T::TRACKED_COMPONENT_CONTAINERS.is_empty() {
            0
        } else {
            self.pending.clock().next()
        };
        let index = objects.add(object.into_components(), tick);
        // The threads that waited meanwhile come before any thread that arrives later.
        parking_lot::RecursiveRwLockWriteGuard::unlock_fair(objects);

        Ok(ObjectIndex::new(object_container_index, index))
    }

    /// Queues `object` to be stored.
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    pub fn try_add_later<T: Object + Send>(&self, object: T) -> Result<(), UnknownObjectType<T>> {
        let Some((object_container_index, _object_container)) = self.object_container_of::<T>()
        else {
            return Err(UnknownObjectType { object });
        };

        self.pending
            .push(AddObject::new(object_container_index, object));
        Ok(())
    }

    /// The object container that stores objects of type `T`, with its index.
    fn object_container_of<T: Object>(
        &self,
    ) -> Option<(ObjectContainerIndex, &ObjectContainerOf<T>)> {
        let object_container_index = *self
            .object_container_indices_by_type
            .get(&TypeId::of::<ObjectContainerOf<T>>())?;
        let object_container = self
            .object_containers
            .get(object_container_index)?
            .as_any()
            .downcast_ref::<ObjectContainerOf<T>>()?;

        Some((object_container_index, object_container))
    }

    /// Queues the removal of an object. An object that doesn't exist when the removal is
    /// applied is left out.
    ///
    /// Queued operations are applied in the order they were queued. When they are applied is
    /// not specified, except that [`apply_pending`](Self::apply_pending) applies them.
    pub fn remove_later(&self, index: ObjectIndex) {
        self.pending.push(RemoveObject { index });
    }

    /// Queues `update` for every object that `descriptor` covers, with the object's components
    /// for writing.
    ///
    /// It is called for the objects that exist when the queue is applied. `update` runs while
    /// their object type is locked for writing, so taking a view in it panics.
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container, or if its list names a component type
    /// twice.
    #[track_caller]
    pub fn bulk_update_later<L, F>(&self, descriptor: &ViewDescriptor<L>, update: F)
    where
        L: ComponentList,
        F: for<'m> FnMut(ObjectIndex, L::Muts<'m>) + Send + 'static,
    {
        assert!(
            Arc::ptr_eq(&self.object_containers, &descriptor.object_containers),
            "the view descriptor was created by another container"
        );

        // Without an object type there is no object to call `update` for.
        if !descriptor.parts.is_empty() {
            self.pending
                .push(BulkUpdate::<L, F>::new(&descriptor.parts, update));
        }
    }

    /// Applies the operations queued before the call, in the order they were queued, and waits
    /// for locks if it has to.
    ///
    /// # Panics
    ///
    /// If the current thread holds a view, or is applying queued operations already.
    #[track_caller]
    pub fn apply_pending(&self) {
        self.pending.apply(&self.object_containers, &self.gate);
    }
}
