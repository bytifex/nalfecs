use std::any::type_name;

use crate::{
    Container, Object, ObjectContainerIndex, ObjectTypeNotStored, object_container::ObjectContainer,
};

/// Builds the type of a list of object types.
///
/// ```
/// # pub struct Position(pub f32);
/// # #[nalfecs::object]
/// # pub struct Enemy { position: Position }
/// # #[nalfecs::object]
/// # pub struct Rock { position: Position }
/// type Saved = nalfecs::ObjectTypes![Enemy, Rock];
/// ```
#[macro_export]
macro_rules! ObjectTypes {
    () => { () };
    ($object_type:ty $(, $($tail:tt)*)?) => {
        ($object_type, $crate::ObjectTypes![$($($tail)*)?])
    };
}

/// A list of object types, as [`ObjectTypes!`] builds it: `()` is the empty list, and
/// `(Head, Tail)` is the object type `Head` followed by the list `Tail`.
pub trait ObjectTypeList: sealed::Sealed {
    /// Appends every object type of the list to `listed`, in the order of the list. It fails
    /// at the first one that `container` wasn't built to store.
    #[doc(hidden)]
    fn list(
        container: &Container,
        listed: &mut Vec<ListedObjectType>,
    ) -> Result<(), ObjectTypeNotStored>;
}

/// One object type of a list, as a container stores it.
pub struct ListedObjectType {
    /// Names the object container of the object type.
    pub(crate) index: ObjectContainerIndex,
    /// The name that its objects are saved under.
    pub(crate) name: &'static str,
    /// Its name as `std::any::type_name` gives it.
    pub(crate) type_name: &'static str,
}

impl ObjectTypeList for () {
    fn list(
        _container: &Container,
        _listed: &mut Vec<ListedObjectType>,
    ) -> Result<(), ObjectTypeNotStored> {
        Ok(())
    }
}

impl<Head: Object, Tail: ObjectTypeList> ObjectTypeList for (Head, Tail) {
    fn list(
        container: &Container,
        listed: &mut Vec<ListedObjectType>,
    ) -> Result<(), ObjectTypeNotStored> {
        let index = container
            .shared()
            .object_container_index_of::<Head>()
            .ok_or_else(ObjectTypeNotStored::of::<Head>)?;
        listed.push(ListedObjectType {
            index,
            name: Head::NAME,
            type_name: type_name::<Head>(),
        });

        Tail::list(container, listed)
    }
}

/// The object types of the list `L` as `container` stores them, in the order of the list. It
/// fails if the container wasn't built to store one of them.
///
/// # Panics
///
/// If the list has an object type twice, or two object types with the same name.
#[track_caller]
pub(crate) fn listed<L: ObjectTypeList>(
    container: &Container,
) -> Result<Vec<ListedObjectType>, ObjectTypeNotStored> {
    let mut listed = Vec::new();
    L::list(container, &mut listed)?;

    for (place, object_type) in listed.iter().enumerate() {
        for earlier in &listed[..place] {
            assert!(
                earlier.index != object_type.index,
                "the object type `{}` is in the list twice",
                object_type.type_name
            );
            assert!(
                earlier.name != object_type.name,
                "the object types `{}` and `{}` would both be saved under the name `{}`",
                earlier.type_name,
                object_type.type_name,
                object_type.name
            );
        }
    }

    Ok(listed)
}

/// Calls `lock` with the object container of each object type of `listed`, which are those of
/// `container`, and returns what it returns in the order of `listed`.
///
/// The calls are in the order of the object containers, which is the order in which sessions
/// lock them: two threads that lock in different orders can wait for each other forever.
pub(crate) fn lock_each<'a, Locked>(
    container: &'a Container,
    listed: &[ListedObjectType],
    mut lock: impl FnMut(ObjectContainerIndex, &'a dyn ObjectContainer) -> Locked,
) -> Vec<Locked> {
    let mut places: Vec<usize> = (0..listed.len()).collect();
    places.sort_unstable_by_key(|place| listed[*place].index);

    let mut locked: Vec<Option<Locked>> = listed.iter().map(|_| None).collect();
    for place in places {
        let index = listed[place].index;
        let object_container = &*container.shared().object_containers[index.position()];
        locked[place] = Some(lock(index, object_container));
    }

    locked.into_iter().flatten().collect()
}

mod sealed {
    pub trait Sealed {}

    impl Sealed for () {}
    impl<Head, Tail: Sealed> Sealed for (Head, Tail) {}
}
