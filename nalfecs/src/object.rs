use crate::ObjectContainer;

/// A struct marked with [`#[nalfecs::object]`](macro@crate::object), which
/// implements this trait. Objects are `Send`, because
/// [`Container::add_later`](crate::Container::add_later) can queue them on
/// one thread and another can apply the add.
pub trait Object: Send {
    /// The object container storing objects of this type.
    type Container: ObjectContainer + 'static;
}
