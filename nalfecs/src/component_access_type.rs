/// Whether a component container is locked for reading or for writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentAccessType {
    /// For reading.
    Immutable,
    /// For writing.
    Mutable,
}
