use bytifex_utils::containers::slot_map::DefaultSlotMapIndex;

/// Index of an object inside its object container. It stays valid while the
/// object is alive, even when the object's components move in dense storage.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct ObjectIndexInObjectContainer(pub(crate) DefaultSlotMapIndex);

impl From<DefaultSlotMapIndex> for ObjectIndexInObjectContainer {
    fn from(value: DefaultSlotMapIndex) -> Self {
        Self(value)
    }
}

impl From<ObjectIndexInObjectContainer> for DefaultSlotMapIndex {
    fn from(value: ObjectIndexInObjectContainer) -> Self {
        value.0
    }
}
