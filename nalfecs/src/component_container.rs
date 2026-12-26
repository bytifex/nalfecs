use crate::tick::Tick;

/// The number of a component container within its object container.
pub type ComponentContainerId = u16;

/// Densely packed storage for one component type of an object container.
///
/// A component's position matches the position of its object among the object indices of the
/// object container, so every component container of one object container lists the
/// components of the same objects in the same order.
pub struct ComponentContainer<T> {
    inner: Vec<T>,
    /// For each component the tick of its last change, if the changes are tracked.
    changed_at: Option<Vec<Tick>>,
}

impl<T> Default for ComponentContainer<T> {
    fn default() -> Self {
        Self {
            inner: Vec::new(),
            changed_at: None,
        }
    }
}

impl<T> ComponentContainer<T> {
    pub(crate) fn as_slice(&self) -> &[T] {
        &self.inner
    }

    /// For each component the tick of its last change, if the changes are tracked.
    pub(crate) fn changed_at(&self) -> Option<&[Tick]> {
        self.changed_at.as_deref()
    }

    /// The components, and for each of them the tick of its last change, if the changes are
    /// tracked. Whoever changes a component writes the tick of the change there.
    pub(crate) fn split_mut(&mut self) -> (&mut [T], Option<&mut [Tick]>) {
        (&mut self.inner, self.changed_at.as_deref_mut())
    }

    /// Starts tracking changes. The components that exist already count as never changed.
    pub(crate) fn track(&mut self) {
        if self.changed_at.is_none() {
            self.changed_at = Some(vec![0; self.inner.len()]);
        }
    }

    /// Makes room for `additional` more components.
    pub(crate) fn reserve(&mut self, additional: usize) {
        self.inner.reserve(additional);
        if let Some(changed_at) = &mut self.changed_at {
            changed_at.reserve(additional);
        }
    }

    /// Appends a component, changed at `tick`. The other component containers of the object
    /// type must get the same object's components, or they no longer list the same objects in
    /// the same order.
    pub(crate) fn push(&mut self, item: T, tick: Tick) {
        self.inner.push(item);
        if let Some(changed_at) = &mut self.changed_at {
            changed_at.push(tick);
        }
    }

    /// Takes out the component at `position`, and moves the last one there. The other component
    /// containers of the object type must get the same call, or they no longer list the same
    /// objects in the same order.
    pub(crate) fn swap_remove(&mut self, position: usize) -> T {
        if let Some(changed_at) = &mut self.changed_at {
            changed_at.swap_remove(position);
        }

        self.inner.swap_remove(position)
    }
}
