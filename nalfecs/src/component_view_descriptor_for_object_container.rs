use crate::__private::ComponentAccessType;

pub type ComponentContainerId = u16;

pub struct ComponentViewDescriptorForObjectContainer {
    object_container_type_id: std::any::TypeId,
    component_container_accesses: Vec<(ComponentContainerId, ComponentAccessType)>,
    lock_order: Vec<usize>,
}

impl ComponentViewDescriptorForObjectContainer {
    /// # Panics
    ///
    /// Panics if the same component container is accessed more than once,
    /// because locking it twice would deadlock.
    pub fn new<ContainerType: 'static>(
        component_container_accesses: Vec<(ComponentContainerId, ComponentAccessType)>,
    ) -> Self {
        // Every view and every add/remove locks the component containers in
        // ascending id order. A single global order makes deadlocks between
        // them impossible without a container-wide lock.
        let mut lock_order: Vec<usize> = (0..component_container_accesses.len()).collect();
        lock_order.sort_unstable_by_key(|&position| component_container_accesses[position].0);

        if let Some(duplicate) = lock_order.windows(2).find(|positions| {
            component_container_accesses[positions[0]].0
                == component_container_accesses[positions[1]].0
        }) {
            panic!(
                "component container {} is accessed more than once in a view; this would deadlock",
                component_container_accesses[duplicate[0]].0
            );
        }

        Self {
            object_container_type_id: std::any::TypeId::of::<ContainerType>(),
            component_container_accesses,
            lock_order,
        }
    }

    pub fn object_container_type_id(&self) -> std::any::TypeId {
        self.object_container_type_id
    }

    pub fn number_of_components(&self) -> usize {
        self.component_container_accesses.len()
    }

    pub fn component_container_accesses(&self) -> &[(ComponentContainerId, ComponentAccessType)] {
        &self.component_container_accesses
    }

    /// Positions in [`Self::component_container_accesses`] in the order their
    /// locks must be acquired.
    pub fn lock_order(&self) -> &[usize] {
        &self.lock_order
    }
}
