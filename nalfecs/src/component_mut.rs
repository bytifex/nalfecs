use std::{
    fmt,
    ops::{Deref, DerefMut},
};

use crate::tick::Tick;

/// A component of an object, for reading and writing.
///
/// If the component's changes are tracked, writing it records the change. Reading it doesn't.
pub struct ComponentMut<'m, C> {
    component: &'m mut C,
    /// Where the tick of the component's last change is kept, if its changes are tracked.
    changed_at: Option<&'m mut Tick>,
    /// The tick of the changes that are made through this accessor.
    tick: Tick,
}

impl<'m, C> ComponentMut<'m, C> {
    pub(crate) fn new(component: &'m mut C, changed_at: Option<&'m mut Tick>, tick: Tick) -> Self {
        Self {
            component,
            changed_at,
            tick,
        }
    }

    /// Replaces the component.
    pub fn set(&mut self, value: C) {
        self.record_change();
        *self.component = value;
    }

    fn record_change(&mut self) {
        if let Some(changed_at) = &mut self.changed_at {
            **changed_at = self.tick;
        }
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
        self.record_change();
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
