use crate::{__private::ComponentAccessType, ComponentAccess};

/// A component of an object type, by its position in the struct's fields.
pub type ComponentContainerId = u16;

/// Which component containers of one object container a view locks.
pub(crate) struct ComponentViewDescriptorForObjectContainer {
    component_container_accesses: Vec<(ComponentContainerId, ComponentAccessType)>,
    lock_order: Vec<usize>,
}

impl ComponentViewDescriptorForObjectContainer {
    /// `None` if a component type is not in `component_type_ids` (the
    /// object container's components, in field order). The caller rejects
    /// duplicate component types.
    pub(crate) fn new(
        component_type_ids: &[std::any::TypeId],
        component_accesses: &[ComponentAccess],
    ) -> Option<Self> {
        let component_container_accesses: Vec<_> = component_accesses
            .iter()
            .map(|access| {
                let id = component_type_ids
                    .iter()
                    .position(|type_id| *type_id == access.type_id())?;
                let access_type = if access.is_mutable() {
                    ComponentAccessType::Mutable
                } else {
                    ComponentAccessType::Immutable
                };
                Some((id as ComponentContainerId, access_type))
            })
            .collect::<Option<_>>()?;

        // Every view locks the component containers in ascending id order. A
        // single order makes deadlocks between views impossible.
        let mut lock_order: Vec<usize> = (0..component_container_accesses.len()).collect();
        lock_order.sort_unstable_by_key(|&position| component_container_accesses[position].0);

        Some(Self {
            component_container_accesses,
            lock_order,
        })
    }

    pub(crate) fn component_container_accesses(
        &self,
    ) -> &[(ComponentContainerId, ComponentAccessType)] {
        &self.component_container_accesses
    }

    /// Positions in [`Self::component_container_accesses`] in the order their
    /// locks must be acquired.
    pub(crate) fn lock_order(&self) -> &[usize] {
        &self.lock_order
    }
}
