/// Index of an object inside its object container. Stays valid while the
/// object exists, even though removing other objects moves its components.
/// The slot is reused by later objects, with a newer version.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjectIndexInObjectContainer {
    pub(crate) slot: usize,
    pub(crate) version: u64,
}
