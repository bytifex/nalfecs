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
        Self::new()
    }
}

impl<T> ComponentContainer<T> {
    pub fn new() -> Self {
        Self {
            inner: Vec::new(),
            changed_at: None,
        }
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn as_slice(&self) -> &[T] {
        &self.inner
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.inner.iter()
    }

    /// The component at `position` in the dense storage.
    pub fn get(&self, position: usize) -> Option<&T> {
        self.inner.get(position)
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

    /// Appends a component, changed at `tick`. The other component containers of the object
    /// type must get the same object's components, or they no longer list the same objects in
    /// the same order.
    #[doc(hidden)]
    pub fn __push(&mut self, item: T, tick: Tick) {
        self.inner.push(item);
        if let Some(changed_at) = &mut self.changed_at {
            changed_at.push(tick);
        }
    }

    /// Takes out the component at `position`, and moves the last one there. The other component
    /// containers of the object type must get the same call, or they no longer list the same
    /// objects in the same order.
    #[doc(hidden)]
    pub fn __swap_remove(&mut self, position: usize) -> T {
        if let Some(changed_at) = &mut self.changed_at {
            changed_at.swap_remove(position);
        }

        self.inner.swap_remove(position)
    }
}
