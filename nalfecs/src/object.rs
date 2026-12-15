use crate::ObjectContainer;

/// A struct marked with [`#[nalfecs::object]`](macro@crate::object), which
/// implements this trait. Objects are `Send`, because a deferred scope can
/// queue them on one thread and apply them on another.
pub trait Object: Send {
    /// The object container storing objects of this type.
    type Container: ObjectContainer + 'static;
}
