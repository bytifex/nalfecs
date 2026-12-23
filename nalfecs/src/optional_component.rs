use crate::{ComponentMut, ComponentRef, component_list::ComponentSlice};

/// A component that an object's type may lack, or may hold in an `Option`.
///
/// `Option<C>` in `component_types!` hands out one of these for each object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionalComponent<P, O> {
    /// The object's type has a component of type `C`.
    Present(P),
    /// The object's type has a component of type `Option<C>`, and this is it.
    Optional(O),
    /// The object's type has neither.
    Absent,
}

/// An [`OptionalComponent`] for reading.
pub type OptionalComponentRef<'v, C> =
    OptionalComponent<ComponentRef<'v, C>, ComponentRef<'v, Option<C>>>;

/// An [`OptionalComponent`] of every object of one object type, for reading.
pub(crate) type OptionalComponentSlice<'v, C> =
    OptionalComponent<ComponentSlice<'v, C>, ComponentSlice<'v, Option<C>>>;

/// An [`OptionalComponent`] for reading and writing.
pub type OptionalComponentMut<'m, C> =
    OptionalComponent<ComponentMut<'m, C>, ComponentMut<'m, Option<C>>>;

impl<C> OptionalComponentRef<'_, C> {
    /// The component, if the object has one.
    pub fn get(&self) -> Option<&C> {
        match self {
            Self::Present(component) => Some(component),
            Self::Optional(component) => Option::as_ref(component),
            Self::Absent => None,
        }
    }
}

impl<C> OptionalComponentMut<'_, C> {
    /// The component, if the object has one.
    pub fn get(&self) -> Option<&C> {
        match self {
            Self::Present(component) => Some(component),
            Self::Optional(component) => Option::as_ref(component),
            Self::Absent => None,
        }
    }
}
