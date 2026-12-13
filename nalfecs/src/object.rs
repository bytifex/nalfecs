use crate::ObjectContainer;

/// A struct marked with [`#[nalfecs::object]`](crate::object), which
/// implements this trait.
pub trait Object {
    /// The object container storing objects of this type.
    type Container: ObjectContainer + 'static;
}
