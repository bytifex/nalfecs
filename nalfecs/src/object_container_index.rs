use crate::GenerationalSlotMapIndex;

/// Index of an `ObjectContainer` inside `Container`
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjectContainerIndex(pub(crate) GenerationalSlotMapIndex);
