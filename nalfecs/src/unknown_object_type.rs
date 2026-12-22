use std::{any::type_name, fmt};

/// A container was given an object of a type that it wasn't built to store.
pub struct UnknownObjectType<T> {
    /// The object that was not stored.
    pub object: T,
}

impl<T> fmt::Debug for UnknownObjectType<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnknownObjectType")
            .field("object_type", &type_name::<T>())
            .finish_non_exhaustive()
    }
}

impl<T> fmt::Display for UnknownObjectType<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the container stores no objects of type `{}`",
            type_name::<T>()
        )
    }
}

impl<T> std::error::Error for UnknownObjectType<T> {}
