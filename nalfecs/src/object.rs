use std::any::{Any, TypeId};

use crate::{ComponentContainerId, ComponentContainers};

/// A type whose values a container can store, with one component per field.
///
/// `#[nalfecs::object]` implements it.
pub trait Object: Sized + Send + Sync + 'static {
    /// One component container per field, in field order.
    #[doc(hidden)]
    type ComponentContainers: ComponentContainers;

    /// The component containers of the fields whose changes are tracked.
    #[doc(hidden)]
    const TRACKED_COMPONENT_CONTAINERS: &'static [ComponentContainerId];

    /// The name of the object type: that of its struct.
    #[doc(hidden)]
    const NAME: &'static str;

    /// The names of the fields, in field order.
    #[doc(hidden)]
    const COMPONENT_NAMES: &'static [&'static str];

    /// The fields of the object, in field order.
    #[doc(hidden)]
    fn into_components(self) -> <Self::ComponentContainers as ComponentContainers>::Components;

    /// The object with the given fields, which are in field order.
    #[doc(hidden)]
    fn from_components(
        components: <Self::ComponentContainers as ComponentContainers>::Components,
    ) -> Self;

    /// The field of the type `component_type`, if there is one.
    #[doc(hidden)]
    fn component(&self, component_type: TypeId) -> Option<&dyn Any>;
}
