use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::Arc,
};

use crate::{
    ComponentList, ComponentTypes, ContainerBuilder, Covers, Object, ObjectContainerIndex,
    ObjectIndex, ObjectTypeNotStored, TryViewOnError, UnknownObjectType, View, ViewDescriptor,
    WouldBlock,
    add_object::AddObject,
    bulk_update::BulkUpdate,
    gate::Gate,
    lock_scope,
    object_container::{ObjectContainer, ObjectContainerOf},
    pending::{PendingQueue, RemoveObject},
    tick::ChangeClock,
    view::WhenLocked,
    view_descriptor::ViewDescriptorPart,
};

pub(crate) type ObjectContainers = [Box<dyn ObjectContainer>];

/// What the handles of one container share.
pub(crate) struct ContainerShared {
    /// One object container per object type. An `ObjectContainerIndex` names the one at its
    /// position.
    pub(crate) object_containers: Vec<Box<dyn ObjectContainer>>,
    object_container_indices_by_type: HashMap<TypeId, ObjectContainerIndex>,
    /// Shared with the buffers of the threads that queue while they hold a view.
    pub(crate) pending: Arc<PendingQueue>,
    pub(crate) gate: Gate,
    pub(crate) clock: ChangeClock,
}

/// Stores objects of the object types it was built with. A clone is another handle to the same
/// objects.
#[derive(Clone)]
pub struct Container {
    shared: Arc<ContainerShared>,
}

impl Container {
    /// A builder for a container, which is given the object types that the container stores.
    pub fn builder() -> ContainerBuilder {
        ContainerBuilder::default()
    }

    /// A container that stores objects in `object_containers`, which must be of different
    /// types.
    pub(crate) fn new(object_containers: Vec<Box<dyn ObjectContainer>>) -> Self {
        let object_container_indices_by_type = object_containers
            .iter()
            .enumerate()
            .map(|(position, object_container)| {
                let object_container: &dyn Any = object_container.as_ref();

                (
                    object_container.type_id(),
                    ObjectContainerIndex::new(position),
                )
            })
            .collect();

        Container {
            shared: Arc::new(ContainerShared {
                object_containers,
                object_container_indices_by_type,
                pending: Arc::default(),
                gate: Gate::default(),
                clock: ChangeClock::default(),
            }),
        }
    }

    /// Creates a view descriptor for a list of component types, e.g.
    /// `component_types!(Position, Health)`.
    pub fn view_descriptor<L: ComponentList>(
        &self,
        _component_types: ComponentTypes<L>,
    ) -> ViewDescriptor<L> {
        ViewDescriptor::new(&self.shared)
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
    /// It compiles only if `T` has every component that the list requires. It fails if the
    /// container wasn't built to store objects of type `T`.
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container.
    #[track_caller]
    pub fn view_on<'a, T: Object, L: Covers<T>>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
    ) -> Result<View<'a, L>, ObjectTypeNotStored> {
        match self.lock_view_on::<T, L>(descriptor, WhenLocked::Wait) {
            Ok(view) => Ok(view),
            Err(TryViewOnError::ObjectTypeNotStored(error)) => Err(error),
            Err(TryViewOnError::WouldBlock) => unreachable!("waiting for a lock doesn't fail"),
        }
    }

    /// Like [`view_on`](Self::view_on), but also fails instead of waiting for a lock.
    #[track_caller]
    pub fn try_view_on<'a, T: Object, L: Covers<T>>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
    ) -> Result<View<'a, L>, TryViewOnError> {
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
    ) -> Result<View<'a, L>, TryViewOnError> {
        // Checked first, so that a descriptor of another container panics for every `T`.
        self.assert_created(descriptor);
        let Some((object_container_index, _object_container)) = self.object_container_of::<T>()
        else {
            return Err(TryViewOnError::ObjectTypeNotStored(
                ObjectTypeNotStored::of::<T>(),
            ));
        };
        let parts = descriptor
            .parts
            .iter()
            .filter(|part| part.object_container_index == object_container_index);

        self.lock_view_parts(descriptor, parts, when_locked)
            .map_err(|WouldBlock| TryViewOnError::WouldBlock)
    }

    /// Locks `parts`, which are parts of `descriptor`.
    #[track_caller]
    fn lock_view_parts<'a, L: ComponentList>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
        parts: impl Iterator<Item = &'a ViewDescriptorPart>,
        when_locked: WhenLocked,
    ) -> Result<View<'a, L>, WouldBlock> {
        self.assert_created(descriptor);

        View::lock(&self.shared, parts, when_locked)
    }

    /// # Panics
    ///
    /// If `descriptor` was created by another container.
    #[track_caller]
    fn assert_created<L>(&self, descriptor: &ViewDescriptor<L>) {
        assert!(
            Arc::ptr_eq(&self.shared, &descriptor.container),
            "the view descriptor was created by another container"
        );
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

        let mut objects = self.shared.gate.write(&object_container.objects);
        // Without tracked components, nothing records the tick.
        let tick = if T::TRACKED_COMPONENT_CONTAINERS.is_empty() {
            0
        } else {
            self.shared.clock.next()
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

        self.shared
            .pending
            .push(AddObject::new(object_container_index, object));
        Ok(())
    }

    /// The object container that stores objects of type `T`, with its index.
    fn object_container_of<T: Object>(
        &self,
    ) -> Option<(ObjectContainerIndex, &ObjectContainerOf<T>)> {
        let object_container_index = *self
            .shared
            .object_container_indices_by_type
            .get(&TypeId::of::<ObjectContainerOf<T>>())?;
        let object_container: &dyn Any = self
            .shared
            .object_containers
            .get(object_container_index.position())?
            .as_ref();
        let object_container = object_container.downcast_ref::<ObjectContainerOf<T>>()?;

        Some((object_container_index, object_container))
    }

    /// Queues the removal of an object. An object that doesn't exist when the removal is
    /// applied is left out.
    ///
    /// The operations that one thread queues are applied in the order it queued them. What a
    /// thread queues while it holds a view reaches the queue when its last view ends, and
    /// comes behind what other threads queued until then.
    ///
    /// When queued operations are applied is not specified, except that
    /// [`apply_pending`](Self::apply_pending) applies those that have reached the queue.
    pub fn remove_later(&self, index: ObjectIndex) {
        self.shared.pending.push(RemoveObject { index });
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
            Arc::ptr_eq(&self.shared, &descriptor.container),
            "the view descriptor was created by another container"
        );

        // Without an object type there is no object to call `update` for.
        if !descriptor.parts.is_empty() {
            self.shared
                .pending
                .push(BulkUpdate::<L, F>::new(&descriptor.parts, update));
        }
    }

    /// Applies the operations that reached the queue before the call, in the order they
    /// reached it, and waits for locks if it has to.
    ///
    /// What another thread has queued while it holds a view is not among them before that
    /// thread's last view ends: it is applied then, or by the next call.
    ///
    /// # Panics
    ///
    /// If the current thread holds a view, or is applying queued operations already.
    #[track_caller]
    pub fn apply_pending(&self) {
        self.shared.pending.apply(
            &self.shared.object_containers,
            &self.shared.gate,
            &self.shared.clock,
        );
    }
}
