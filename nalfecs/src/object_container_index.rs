use bytifex_utils::containers::dense_slot_map::DefaultDenseSlotMapIndex;

/// Index of an `ObjectContainer` inside `Container`
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct ObjectContainerIndex(pub(crate) DefaultDenseSlotMapIndex);

impl From<DefaultDenseSlotMapIndex> for ObjectContainerIndex {
    fn from(value: DefaultDenseSlotMapIndex) -> Self {
        Self(value)
    }
}

impl From<ObjectContainerIndex> for DefaultDenseSlotMapIndex {
    fn from(value: ObjectContainerIndex) -> Self {
        value.0
    }
}
