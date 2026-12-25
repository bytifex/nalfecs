/// Values of different types that share the unsized view `D`, in the order they were pushed.
///
/// This is a placeholder that boxes each value. `dyn_vec.md` in the bytifex-utils repository
/// describes the container meant to replace it, which has the same interface.
pub(crate) struct DynVec<D: ?Sized> {
    values: Vec<Box<D>>,
}

impl<D: ?Sized> DynVec<D> {
    pub(crate) const fn new() -> Self {
        Self { values: Vec::new() }
    }

    /// Adds `value` after the values pushed before. `as_dyn` is `|value| value`.
    pub(crate) fn push<T>(&mut self, value: T, as_dyn: fn(Box<T>) -> Box<D>) {
        self.values.push(as_dyn(Box::new(value)));
    }

    /// Moves the values of `other` behind the values of `self`, in their order. `other` is
    /// left empty and keeps its memory.
    pub(crate) fn append(&mut self, other: &mut Self) {
        self.values.append(&mut other.values);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut D> {
        self.values.iter_mut().map(|value| &mut **value)
    }

    /// Drops the values and keeps the memory.
    pub(crate) fn clear(&mut self) {
        self.values.clear();
    }
}

impl<D: ?Sized> Default for DynVec<D> {
    fn default() -> Self {
        Self::new()
    }
}
