use crate::{ObjectContainerIndex, ObjectIndexInObjectContainer};

/// Identifies an object in a [`Container`](crate::Container), as returned by
/// [`Container::add_later`](crate::Container::add_later) and by
/// [`ObjectRef::index`](crate::ObjectRef::index).
///
/// It stays valid while the object exists. Once the object is removed, the
/// index finds nothing, even if a new object reuses its slot. It only works
/// with the `Container` (and its clones) that made it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjectIndex {
    pub(crate) object_container_index: ObjectContainerIndex,
    pub(crate) object_index_in_object_container: ObjectIndexInObjectContainer,
}

impl ObjectIndex {
    #[doc(hidden)]
    #[inline]
    pub fn new(
        object_container_index: ObjectContainerIndex,
        object_index_in_object_container: ObjectIndexInObjectContainer,
    ) -> Self {
        Self {
            object_container_index,
            object_index_in_object_container,
        }
    }

    /// The object type (object container) of the object.
    #[inline]
    pub fn object_container_index(&self) -> ObjectContainerIndex {
        self.object_container_index
    }

    /// The object, within its object container.
    #[inline]
    pub fn object_index_in_object_container(&self) -> ObjectIndexInObjectContainer {
        self.object_index_in_object_container
    }
}
