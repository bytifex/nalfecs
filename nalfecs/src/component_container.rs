/// The number of a component container within its object container.
pub type ComponentContainerId = u16;

/// Densely packed storage for one component type of an object container.
///
/// A component's position matches the position of its object among the object indices of the
/// object container, so every component container of one object container lists the
/// components of the same objects in the same order.
pub struct ComponentContainer<T> {
    inner: Vec<T>,
}

impl<T> Default for ComponentContainer<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ComponentContainer<T> {
    pub fn new() -> Self {
        Self { inner: Vec::new() }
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

    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.inner
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.inner.iter()
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.inner.iter_mut()
    }

    /// The component at `position` in the dense storage.
    pub fn get(&self, position: usize) -> Option<&T> {
        self.inner.get(position)
    }

    /// The component at `position` in the dense storage.
    pub fn get_mut(&mut self, position: usize) -> Option<&mut T> {
        self.inner.get_mut(position)
    }

    /// Appends a component. The other component containers of the object type must get the
    /// same object's components, or they no longer list the same objects in the same order.
    #[doc(hidden)]
    pub fn __push(&mut self, item: T) {
        self.inner.push(item);
    }

    /// Takes out the component at `position`, and moves the last one there. The other component
    /// containers of the object type must get the same call, or they no longer list the same
    /// objects in the same order.
    #[doc(hidden)]
    pub fn __swap_remove(&mut self, position: usize) -> T {
        self.inner.swap_remove(position)
    }
}
