use std::{any::TypeId, collections::HashMap, sync::Arc};

use bytifex_utils::containers::dense_slot_map::DenseSlotMap;

use crate::{
    ComponentAccess, ComponentList, ComponentTypes, ComponentViewDescriptor, ComponentViewIterator,
    ContainerBuilder, Object, ObjectContainer, ObjectContainerFor, ObjectContainerIndex,
    ObjectIndex, UnknownObjectType, View, ViewDescriptor, WouldBlock,
    add_object::AddObject,
    bulk_update::BulkUpdate,
    gate::Gate,
    lock_scope,
    pending::{PendingQueue, RemoveObject},
    view::WhenLocked,
};

pub(crate) type ObjectContainers = DenseSlotMap<Box<dyn ObjectContainer>, ObjectContainerIndex>;

/// A description of components that a [`Container`] can create a view descriptor for.
pub trait ViewDescriptorSource {
    type ViewDescriptor;

    #[doc(hidden)]
    fn view_descriptor(self, container: &Container) -> Self::ViewDescriptor;
}

impl ViewDescriptorSource for &[ComponentAccess] {
    type ViewDescriptor = ComponentViewDescriptor;

    fn view_descriptor(self, container: &Container) -> ComponentViewDescriptor {
        let view_descriptors = container
            .object_containers
            .iter_with_index()
            .filter_map(|(index, object_container)| {
                Some((index, object_container.view_descriptor(self)?))
            })
            .collect();

        ComponentViewDescriptor::new(view_descriptors, self.len())
    }
}

impl<const N: usize> ViewDescriptorSource for &[ComponentAccess; N] {
    type ViewDescriptor = ComponentViewDescriptor;

    fn view_descriptor(self, container: &Container) -> ComponentViewDescriptor {
        self.as_slice().view_descriptor(container)
    }
}

impl<L: ComponentList> ViewDescriptorSource for ComponentTypes<L> {
    type ViewDescriptor = ViewDescriptor<L>;

    fn view_descriptor(self, container: &Container) -> ViewDescriptor<L> {
        ViewDescriptor::new(&container.object_containers)
    }
}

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

    pub fn new(containers: impl IntoIterator<Item = Box<dyn ObjectContainer>>) -> Self {
        let mut object_containers = DenseSlotMap::default();
        let mut object_container_indices_by_type = HashMap::new();

        for container in containers {
            let object_container_type = container.as_any().type_id();
            let object_container_index = object_containers.insert(container);

            // Keep the first container registered for a type; `add` uses it.
            object_container_indices_by_type
                .entry(object_container_type)
                .or_insert(object_container_index);
        }

        Container {
            object_containers: Arc::new(object_containers),
            object_container_indices_by_type: Arc::new(object_container_indices_by_type),
            pending: Arc::default(),
            gate: Arc::default(),
        }
    }

    pub fn get_object_container_for<T>(&self) -> Option<&T::Container>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let object_container_index = self
            .object_container_indices_by_type
            .get(&TypeId::of::<T::Container>())?;
        let container = self.object_containers.get(*object_container_index)?;
        container.as_any().downcast_ref()
    }

    /// Creates a view descriptor for the components `source` lists, e.g.
    /// `component_types!(Position, Health)`.
    pub fn view_descriptor<S: ViewDescriptorSource>(&self, source: S) -> S::ViewDescriptor {
        source.view_descriptor(self)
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

    #[track_caller]
    fn lock_view<'a, L: ComponentList>(
        &'a self,
        descriptor: &'a ViewDescriptor<L>,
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
            descriptor,
            when_locked,
        )
    }

    pub fn iter_component_view_iters<'a>(
        &'a self,
        view_desc: &ComponentViewDescriptor,
    ) -> impl Iterator<Item = ComponentViewIterator<'a>> {
        view_desc
            .view_descriptors
            .iter()
            .filter_map(|(container_index, view_desc)| {
                let container = self.object_containers.get(*container_index)?;
                container
                    .iter_views_for(view_desc)
                    .map(|iter| iter.with_object_container_index(*container_index))
            })
    }

    pub fn get_component_view_iter_for_id<'a>(
        &'a self,
        view_desc: &ComponentViewDescriptor,
        object_index: ObjectIndex,
    ) -> Option<ComponentViewIterator<'a>> {
        for (container_index, view_desc_for_container) in &view_desc.view_descriptors {
            if *container_index == object_index.object_container_index {
                let container = self.object_containers.get(*container_index)?;
                return container
                    .iter_views_for(view_desc_for_container)
                    .map(|iter| iter.with_object_container_index(*container_index));
            }
        }

        None
    }

    pub fn component_iter<'a, T: 'static>(&'a self) -> Box<dyn Iterator<Item = &'a T> + 'a> {
        let view_desc = self.view_descriptor(&[ComponentAccess::immutable::<T>()]);
        let items: Vec<&'a T> = self
            .iter_component_view_iters(&view_desc)
            .flat_map(|iter| {
                let container = iter.component_container_unchecked::<T>(0);
                container.iter().collect::<Vec<_>>()
            })
            .collect();
        Box::new(items.into_iter())
    }

    pub fn component_iter_mut<'a, T: 'static>(
        &'a self,
    ) -> Box<dyn Iterator<Item = &'a mut T> + 'a> {
        let view_desc = self.view_descriptor(&[ComponentAccess::mutable::<T>()]);
        let items: Vec<&'a mut T> = self
            .iter_component_view_iters(&view_desc)
            .flat_map(|mut iter| {
                let container = iter.component_container_mut_unchecked::<T>(0);
                container.iter_mut().collect::<Vec<_>>()
            })
            .collect();
        Box::new(items.into_iter())
    }

    #[must_use]
    pub fn add<T>(&self, object: T) -> Option<ObjectIndex>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let object_container_index = *self
            .object_container_indices_by_type
            .get(&TypeId::of::<T::Container>())?;
        let container = self.object_containers.get(object_container_index)?;
        let typed_container = container.as_any().downcast_ref::<T::Container>()?;

        let object_in_object_container = typed_container.add_object(object);
        Some(ObjectIndex::new(
            object_container_index,
            object_in_object_container,
        ))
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
    pub fn try_add<T>(&self, object: T) -> Result<ObjectIndex, UnknownObjectType<T>>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        lock_scope::assert_holds_no_lock("`try_add` can't be called", "use `try_add_later` there");

        let Some((object_container_index, object_container)) = self.object_container_of::<T>()
        else {
            return Err(UnknownObjectType { object });
        };

        let mut object_indices = self.gate.write(object_container.object_indices());
        let index = object_container.add_locked(&mut object_indices, object);
        // The threads that waited meanwhile come before any thread that arrives later.
        parking_lot::RecursiveRwLockWriteGuard::unlock_fair(object_indices);

        Ok(ObjectIndex::new(object_container_index, index))
    }

    /// Queues `object` to be stored.
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    pub fn try_add_later<T>(&self, object: T) -> Result<(), UnknownObjectType<T>>
    where
        T: Object + Send + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let Some((object_container_index, _object_container)) = self.object_container_of::<T>()
        else {
            return Err(UnknownObjectType { object });
        };

        self.pending
            .push(AddObject::new(object_container_index, object));
        Ok(())
    }

    /// The object container that stores objects of type `T`, with its index.
    fn object_container_of<T>(&self) -> Option<(ObjectContainerIndex, &T::Container)>
    where
        T: Object + 'static,
    {
        let object_container_index = *self
            .object_container_indices_by_type
            .get(&TypeId::of::<T::Container>())?;
        let object_container = self
            .object_containers
            .get(object_container_index)?
            .as_any()
            .downcast_ref::<T::Container>()?;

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

    #[must_use]
    pub fn remove<T>(&self, index: ObjectIndex) -> Option<T>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let container = self.object_containers.get(index.object_container_index)?;
        let typed_container = container.as_any().downcast_ref::<T::Container>()?;
        typed_container.remove_object(index.object_index_in_object_container)
    }
}
