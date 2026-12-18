use bytifex_utils::containers::dense_slot_map::DefaultDenseSlotMapIndex;

/// Index of an object inside its object container. It stays valid while the
/// object is alive, even when the object's components move in dense storage.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct ObjectIndexInObjectContainer(pub(crate) DefaultDenseSlotMapIndex);

impl From<DefaultDenseSlotMapIndex> for ObjectIndexInObjectContainer {
    fn from(value: DefaultDenseSlotMapIndex) -> Self {
        Self(value)
    }
}

impl From<ObjectIndexInObjectContainer> for DefaultDenseSlotMapIndex {
    fn from(value: ObjectIndexInObjectContainer) -> Self {
        value.0
    }
}
