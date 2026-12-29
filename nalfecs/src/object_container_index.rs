/// Names one object container of a `Container`. There is one per object type.
///
/// With the `serde` feature it is saved as a number: the position of the object container
/// among those of its container.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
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
