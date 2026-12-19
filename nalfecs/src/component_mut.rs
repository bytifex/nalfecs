use std::{
    fmt,
    ops::{Deref, DerefMut},
};

/// A component of an object, for reading and writing.
pub struct ComponentMut<'m, C> {
    component: &'m mut C,
}

impl<'m, C> ComponentMut<'m, C> {
    pub(crate) fn new(component: &'m mut C) -> Self {
        Self { component }
    }

    /// Replaces the component.
    pub fn set(&mut self, value: C) {
        *self.component = value;
    }
}

impl<C> Deref for ComponentMut<'_, C> {
    type Target = C;

    fn deref(&self) -> &C {
        self.component
    }
}

impl<C> DerefMut for ComponentMut<'_, C> {
    fn deref_mut(&mut self) -> &mut C {
        self.component
    }
}

impl<C: fmt::Debug> fmt::Debug for ComponentMut<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComponentMut")
            .field("component", self.component)
            .finish()
    }
}
