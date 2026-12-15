use std::any::TypeId;

/// One component type a view needs, whether it reads or writes it, and
/// whether it is optional: one entry of a component list
/// ([`Access::access`](crate::Access)), as
/// [`Container::view_descriptor`](crate::Container::view_descriptor) works
/// it out from the list's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ComponentAccess {
    type_id: TypeId,
    /// For error messages.
    type_name: &'static str,
    mutable: bool,
    optional: bool,
}

impl ComponentAccess {
    /// Reads `T` components, shared with other views reading them.
    pub fn immutable<T: 'static>() -> Self {
        Self {
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            mutable: false,
            optional: false,
        }
    }

    /// Writes `T` components, exclusively.
    pub fn mutable<T: 'static>() -> Self {
        Self {
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            mutable: true,
            optional: false,
        }
    }

    /// Makes the component optional: the view also covers object types that
    /// do not have it, and yields `None` for their objects. Without it, the
    /// view only covers object types that have the component.
    ///
    /// The component is only locked in the object types that have it, but
    /// adds and removes of any object type the view covers stay pending
    /// until the view is dropped (see [Concurrency](crate#concurrency)).
    pub fn optional(self) -> Self {
        Self {
            optional: true,
            ..self
        }
    }

    /// The component type.
    pub fn type_id(&self) -> TypeId {
        self.type_id
    }

    /// The name of the component type, for messages.
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }

    /// Whether the component is written.
    pub fn is_mutable(&self) -> bool {
        self.mutable
    }

    /// Whether the component is optional.
    pub fn is_optional(&self) -> bool {
        self.optional
    }
}
