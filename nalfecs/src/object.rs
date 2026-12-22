use crate::{ComponentContainerId, ComponentContainers};

/// A type whose values a container can store, with one component per field.
///
/// `#[nalfecs::object]` implements it.
pub trait Object: Sized + 'static {
    /// One component container per field, in field order.
    #[doc(hidden)]
    type ComponentContainers: ComponentContainers;

    /// The component containers of the fields whose changes are tracked.
    #[doc(hidden)]
    const TRACKED_COMPONENT_CONTAINERS: &'static [ComponentContainerId];

    /// The fields of the object, in field order.
    #[doc(hidden)]
    fn into_components(self) -> <Self::ComponentContainers as ComponentContainers>::Components;
}
