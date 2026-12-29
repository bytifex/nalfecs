use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
};

use crate::{Object, ObjectContainerIndex, ObjectIndexInObjectContainer};

/// Stands for an object of any type in an [`ObjectIndex`]. It has no values.
pub enum AnyObject {}

/// Refers to one object of a container, or to nothing once that object is removed.
///
/// `T` is the type of the object, if it is known: an `ObjectIndex<Enemy>` refers to an enemy.
/// `ObjectIndex` alone is `ObjectIndex<AnyObject>`, and refers to an object of any type.
///
/// An index with an object type converts to one without with `into()`. The other way is
/// [`typed`](ObjectIndex::typed), which checks the type.
///
/// The index is `Copy`, comparable and hashable whatever `T` is.
///
/// ```
/// # use nalfecs::{Container, ObjectIndex, TaskGuard};
/// # pub struct Position(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ship { position: Position }
/// # #[nalfecs::object]
/// # pub struct Rock { position: Position }
/// # let container = Container::builder()
/// #     .with_container_of::<Ship>()
/// #     .with_container_of::<Rock>()
/// #     .build();
/// # let mut guard = TaskGuard::new();
/// let ship: ObjectIndex<Ship> = container
///     .add_blocking(&mut guard, Ship { position: Position(1.0) })
///     .unwrap();
///
/// let any: ObjectIndex = ship.into();
/// assert_eq!(any.typed::<Ship>(&container), Some(ship));
/// assert!(any.typed::<Rock>(&container).is_none());
/// ```
///
/// # Serialization
///
/// With the `serde` feature the index is saved as the position of its object type among
/// those of the container, and its index among the objects of that type. In JSON:
///
/// ```json
/// {"object_container_index":0,"object_index_in_object_container":{"index":4,"version":7}}
/// ```
///
/// `T` is not saved, and nothing is required of it: an index with an object type and one
/// without are saved alike.
///
/// A loaded index is not checked against a container. It refers to the object that has this
/// index in the container it is used with, or to nothing. The position of an object type is
/// its place in the order in which the builder of the container was given the object types.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
// No bounds: by default the derives would require serde's traits of `T`.
#[cfg_attr(feature = "serde", serde(bound = ""))]
pub struct ObjectIndex<T = AnyObject> {
    pub(crate) object_container_index: ObjectContainerIndex,
    pub(crate) object_index_in_object_container: ObjectIndexInObjectContainer,
    /// A function pointer type, so that the index does not depend on the auto traits of the
    /// object type.
    #[cfg_attr(feature = "serde", serde(skip))]
    _object_type: PhantomData<fn() -> T>,
}

impl<T> ObjectIndex<T> {
    pub(crate) fn new(
        object_container_index: ObjectContainerIndex,
        object_index_in_object_container: ObjectIndexInObjectContainer,
    ) -> Self {
        Self {
            object_container_index,
            object_index_in_object_container,
            _object_type: PhantomData,
        }
    }

    pub fn object_index_in_object_container(&self) -> ObjectIndexInObjectContainer {
        self.object_index_in_object_container
    }

    /// The same index with another object type, which the caller knows to be right.
    pub(crate) fn cast<Other>(self) -> ObjectIndex<Other> {
        ObjectIndex::new(
            self.object_container_index,
            self.object_index_in_object_container,
        )
    }

    /// What the index is compared and hashed by.
    fn key(&self) -> (ObjectContainerIndex, ObjectIndexInObjectContainer) {
        (
            self.object_container_index,
            self.object_index_in_object_container,
        )
    }
}

impl<T: Object> From<ObjectIndex<T>> for ObjectIndex {
    fn from(index: ObjectIndex<T>) -> Self {
        index.cast()
    }
}

// The traits are implemented by hand, because deriving them would require them of `T`.

impl<T> Clone for ObjectIndex<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ObjectIndex<T> {}

impl<T> PartialEq for ObjectIndex<T> {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl<T> Eq for ObjectIndex<T> {}

impl<T> PartialOrd for ObjectIndex<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for ObjectIndex<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

impl<T> Hash for ObjectIndex<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl<T> fmt::Debug for ObjectIndex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectIndex")
            .field("object_container_index", &self.object_container_index)
            .field(
                "object_index_in_object_container",
                &self.object_index_in_object_container,
            )
            .finish()
    }
}
