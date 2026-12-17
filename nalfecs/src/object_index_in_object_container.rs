use crate::GenerationalSlotMapIndex;

/// Index of an object inside its object container. It stays valid while the
/// object is alive, even when the object's components move in dense storage.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct ObjectIndexInObjectContainer(pub(crate) GenerationalSlotMapIndex);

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
