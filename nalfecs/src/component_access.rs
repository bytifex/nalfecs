/// One component type a view needs, and whether it reads or writes it. See
/// [`Container::view_descriptor`](crate::Container::view_descriptor).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ComponentAccess {
    /// Read: shared with other views reading it.
    Immutable(std::any::TypeId),
    /// Written: exclusive.
    Mutable(std::any::TypeId),
}

impl ComponentAccess {
    /// Writes `T` components.
    pub fn mutable<T: 'static>() -> Self {
        ComponentAccess::Mutable(std::any::TypeId::of::<T>())
    }

    /// Reads `T` components.
    pub fn immutable<T: 'static>() -> Self {
        ComponentAccess::Immutable(std::any::TypeId::of::<T>())
    }

    /// The component type.
    pub fn type_id(&self) -> std::any::TypeId {
        match self {
            ComponentAccess::Immutable(type_id) | ComponentAccess::Mutable(type_id) => *type_id,
        }
    }

    /// Whether the component is written.
    pub fn is_mutable(&self) -> bool {
        matches!(self, ComponentAccess::Mutable(_))
    }
}
