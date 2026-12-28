use bytifex_utils::containers::slot_map::SlotMapIndex;

/// The tag of an [`ObjectIndexInObjectContainer`]. It tells such an index from the indices of
/// other slot maps, and has no values.
pub enum InObjectContainer {}

/// Index of an object inside its object container. It stays valid while the
/// object is alive, even when the object's components move in dense storage.
pub type ObjectIndexInObjectContainer = SlotMapIndex<InObjectContainer>;
