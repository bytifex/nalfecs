use crate::GenerationalSlotMapIndex;

/// Index of an object inside its object container. Stays valid while the
/// object exists, even though removing other objects moves its components.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjectIndexInObjectContainer(pub(crate) GenerationalSlotMapIndex);

impl ObjectIndexInObjectContainer {
    /// The index slot, reused by later objects (with a newer version).
    pub(crate) fn slot(&self) -> usize {
        self.0.slot()
    }
}

impl From<GenerationalSlotMapIndex> for ObjectIndexInObjectContainer {
    fn from(value: GenerationalSlotMapIndex) -> Self {
        Self(value)
    }
}

impl From<ObjectIndexInObjectContainer> for GenerationalSlotMapIndex {
    fn from(value: ObjectIndexInObjectContainer) -> Self {
        value.0
    }
}
