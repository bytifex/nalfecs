use crate::{__private::ComponentAccessType, component_access::ComponentAccess};

/// A component of an object type, by its position in the struct's fields.
pub type ComponentContainerId = u16;

/// A component container of one object type, and how a view locks it.
pub(crate) type ComponentContainerAccess = (ComponentContainerId, ComponentAccessType);

/// Which component containers of one object container a view locks.
pub(crate) struct ComponentViewDescriptorForObjectContainer {
    /// One entry per component of the view, in view order: `None` for an
    /// optional component this object type does not have.
    component_container_accesses: Vec<Option<ComponentContainerAccess>>,
    /// The positions of the present components, by ascending id.
    lock_order: Vec<usize>,
}

impl ComponentViewDescriptorForObjectContainer {
    /// `None` if a required component type is not in `component_type_ids`
    /// (the object container's components, in field order): the view does
    /// not cover this object type. The caller rejects duplicate component
    /// types.
    pub(crate) fn new(
        component_type_ids: &[std::any::TypeId],
        component_accesses: &[ComponentAccess],
    ) -> Option<Self> {
        let component_container_accesses: Vec<Option<ComponentContainerAccess>> =
            component_accesses
                .iter()
                .map(|access| {
                    let id = component_type_ids
                        .iter()
                        .position(|type_id| *type_id == access.type_id());
                    match id {
                        Some(id) => {
                            let access_type = if access.is_mutable() {
                                ComponentAccessType::Mutable
                            } else {
                                ComponentAccessType::Immutable
                            };
                            Some(Some((id as ComponentContainerId, access_type)))
                        }
                        None if access.is_optional() => Some(None),
                        None => None,
                    }
                })
                .collect::<Option<_>>()?;

        // Every view locks the component containers in ascending id order. A
        // single order makes deadlocks between views impossible.
        let mut lock_order: Vec<(usize, ComponentContainerId)> = component_container_accesses
            .iter()
            .enumerate()
            .filter_map(|(position, access)| Some((position, access.as_ref()?.0)))
            .collect();
        lock_order.sort_unstable_by_key(|&(_, id)| id);

        Some(Self {
            component_container_accesses,
            lock_order: lock_order
                .into_iter()
                .map(|(position, _)| position)
                .collect(),
        })
    }

    pub(crate) fn component_container_accesses(&self) -> &[Option<ComponentContainerAccess>] {
        &self.component_container_accesses
    }

    /// Positions in [`Self::component_container_accesses`] of the present
    /// components, in the order their locks must be acquired.
    pub(crate) fn lock_order(&self) -> &[usize] {
        &self.lock_order
    }
}
