use std::marker::PhantomData;

/// The [`Container`](crate::Container) has no object container for the
/// object type `T`, so it does not store `T` objects. Returned by
/// [`Container::pending_operations`](crate::Container::pending_operations),
/// and the [source](std::error::Error::source) of [`ObjectNotAdded`].
pub struct MissingContainerForObjectType<T>(PhantomData<fn() -> T>);

impl<T> MissingContainerForObjectType<T> {
    pub(crate) fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T> Clone for MissingContainerForObjectType<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for MissingContainerForObjectType<T> {}

impl<T> PartialEq for MissingContainerForObjectType<T> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<T> Eq for MissingContainerForObjectType<T> {}

/// Names the object type, which need not be `Debug`.
impl<T> std::fmt::Debug for MissingContainerForObjectType<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MissingContainerForObjectType")
            .field("object_type", &std::any::type_name::<T>())
            .finish()
    }
}

impl<T> std::fmt::Display for MissingContainerForObjectType<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the container has no object container for `{}`",
            std::any::type_name::<T>()
        )
    }
}

impl<T> std::error::Error for MissingContainerForObjectType<T> {}

/// Returned by [`Container::add_later`](crate::Container::add_later) when the
/// [`Container`](crate::Container) has no object container for `T`: the
/// object was not added. Get it back with [`ObjectNotAdded::into_object`].
/// Its [source](std::error::Error::source) is the
/// [`MissingContainerForObjectType`].
pub struct ObjectNotAdded<T> {
    object: T,
    cause: MissingContainerForObjectType<T>,
}

impl<T> ObjectNotAdded<T> {
    pub(crate) fn new(object: T) -> Self {
        Self {
            object,
            cause: MissingContainerForObjectType::new(),
        }
    }

    /// The object that was not added.
    pub fn object(&self) -> &T {
        &self.object
    }

    /// Gives back the object that was not added.
    pub fn into_object(self) -> T {
        self.object
    }

    /// Why it was not added.
    pub fn cause(&self) -> MissingContainerForObjectType<T> {
        self.cause
    }
}

/// Names the object type; the object itself need not be `Debug`.
impl<T> std::fmt::Debug for ObjectNotAdded<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectNotAdded")
            .field("object_type", &std::any::type_name::<T>())
            .finish_non_exhaustive()
    }
}

impl<T> std::fmt::Display for ObjectNotAdded<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the `{}` object was not added",
            std::any::type_name::<T>()
        )
    }
}

impl<T: 'static> std::error::Error for ObjectNotAdded<T> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}
