use std::{any::TypeId, collections::HashMap, sync::Arc};

use crate::{
    ComponentAccess, ComponentView, ComponentViewDescriptor, ComponentViewIterator,
    GenerationalSlotMap, Object,
    ObjectContainer, ObjectContainerFor, ObjectContainerIndex, ObjectIndex,
};

#[derive(Clone)]
pub struct Container {
    object_containers: Arc<GenerationalSlotMap<Box<dyn ObjectContainer>>>,
    object_container_indices_by_type: Arc<HashMap<TypeId, ObjectContainerIndex>>,
}

impl Container {
    pub fn new(containers: impl IntoIterator<Item = Box<dyn ObjectContainer>>) -> Self {
        let mut object_containers = GenerationalSlotMap::default();
        let mut object_container_indices_by_type = HashMap::new();

        for container in containers {
            let object_container_type = container.as_any().type_id();
            let object_container_index =
                ObjectContainerIndex(object_containers.create_object(container));

            // Keep the first container for a type to match previous first_index behavior.
            object_container_indices_by_type
                .entry(object_container_type)
                .or_insert(object_container_index);
        }

        Container {
            object_containers: Arc::new(object_containers),
            object_container_indices_by_type: Arc::new(object_container_indices_by_type),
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
        let container = self.object_containers.get_ref(object_container_index.0)?;
        container.as_any().downcast_ref()
    }

    /// # Panics
    ///
    /// Panics if a component type is listed more than once, because locking
    /// it twice would deadlock.
    #[track_caller]
    pub fn view_descriptor(
        &self,
        component_accesses: &[ComponentAccess],
    ) -> ComponentViewDescriptor {
        for (position, access) in component_accesses.iter().enumerate() {
            if component_accesses[..position]
                .iter()
                .any(|earlier| earlier.type_id() == access.type_id())
            {
                panic!(
                    "component at index {position} is already part of the view; requesting a component type more than once would deadlock"
                );
            }
        }

        let view_descriptors = self
            .object_containers
            .iter()
            .filter_map(|(index, container)| {
                Some((
                    ObjectContainerIndex(index),
                    container.view_descriptor(component_accesses)?,
                ))
            })
            .collect();

        ComponentViewDescriptor::new(view_descriptors, component_accesses.len())
    }

    pub fn iter_component_view_iters<'a>(
        &'a self,
        view_desc: &ComponentViewDescriptor,
    ) -> impl Iterator<Item = ComponentViewIterator<'a>> {
        view_desc
            .view_descriptors
            .iter()
            .filter_map(|(container_index, view_desc)| {
                let container = self.object_containers.get_ref(container_index.0)?;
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
                let container = self.object_containers.get_ref(container_index.0)?;
                return container
                    .iter_views_for(view_desc_for_container)
                    .map(|iter| iter.with_object_container_index(*container_index));
            }
        }

        None
    }

    /// Locks the component containers of every object container matching
    /// `view_desc`. The locks are held until the returned view is dropped.
    pub fn lock_view(&self, view_desc: &ComponentViewDescriptor) -> ComponentView<'_> {
        ComponentView::new(
            self.iter_component_view_iters(view_desc).collect(),
            view_desc.number_of_components(),
        )
    }

    /// Like [`Container::lock_view`], but only locks the object container
    /// that `object_index` belongs to.
    pub fn lock_view_for_object(
        &self,
        view_desc: &ComponentViewDescriptor,
        object_index: ObjectIndex,
    ) -> ComponentView<'_> {
        ComponentView::new(
            self.get_component_view_iter_for_id(view_desc, object_index)
                .into_iter()
                .collect(),
            view_desc.number_of_components(),
        )
    }

    /// Calls `f` with an iterator over every `T` component. The components are
    /// locked for reading while `f` runs.
    pub fn component_iter<T: 'static, R>(
        &self,
        f: impl FnOnce(&mut dyn Iterator<Item = &T>) -> R,
    ) -> R {
        let view_desc = self.view_descriptor(&[ComponentAccess::immutable::<T>()]);
        let mut view = self.lock_view(&view_desc);
        let mut iter = view
            .object_container_views_mut()
            .flat_map(|object_container_view| {
                object_container_view.split().next_immutable::<T>().iter()
            });
        f(&mut iter)
    }

    /// Calls `f` with an iterator over every `T` component. The components are
    /// locked for writing while `f` runs.
    pub fn component_iter_mut<T: 'static, R>(
        &self,
        f: impl FnOnce(&mut dyn Iterator<Item = &mut T>) -> R,
    ) -> R {
        let view_desc = self.view_descriptor(&[ComponentAccess::mutable::<T>()]);
        let mut view = self.lock_view(&view_desc);
        let mut iter = view
            .object_container_views_mut()
            .flat_map(|object_container_view| {
                object_container_view.split().next_mutable::<T>().iter_mut()
            });
        f(&mut iter)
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
        let container = self.object_containers.get_ref(object_container_index.0)?;
        let typed_container = container.as_any().downcast_ref::<T::Container>()?;

        let object_in_object_container = typed_container.add_object(object);
        Some(ObjectIndex::new(
            object_container_index,
            object_in_object_container,
        ))
    }

    #[must_use]
    pub fn remove<T>(&self, index: ObjectIndex) -> Option<T>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let container = self
            .object_containers
            .get_ref(index.object_container_index.0)?;
        let typed_container = container.as_any().downcast_ref::<T::Container>()?;
        typed_container.remove_object(index.object_index_in_object_container)
    }
}
