use std::ops::Deref;

/// A component of an object, for reading.
#[derive(Debug)]
pub struct ComponentRef<'v, C> {
    component: &'v C,
}

impl<'v, C> ComponentRef<'v, C> {
    pub(crate) fn new(component: &'v C) -> Self {
        Self { component }
    }
}

impl<C> Deref for ComponentRef<'_, C> {
    type Target = C;

    fn deref(&self) -> &C {
        self.component
    }
}

impl<C> Clone for ComponentRef<'_, C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C> Copy for ComponentRef<'_, C> {}
