/// Names one object container of a `Container`. There is one per object type.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjectContainerIndex(usize);

impl ObjectContainerIndex {
    /// The index of the object container at `position` among those of its container.
    pub(crate) fn new(position: usize) -> Self {
        Self(position)
    }

    pub(crate) fn position(self) -> usize {
        self.0
    }
}
