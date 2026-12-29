use std::{
    any::{Any, type_name},
    marker::PhantomData,
};

use serde::{Serialize, Serializer, ser::SerializeMap};

use crate::{
    ComponentContainer, ComponentContainers, Container, Object, ObjectContainerIndex,
    ObjectTypeNotStored, TaskGuard, apply_scope,
    object_container::{ErasedObjects, ObjectIndices, Objects},
    view_descriptors::LockedObjectContainer,
};

/// Builds the type of a list of object types.
///
/// ```
/// # #[derive(serde::Serialize)]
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

/// A list of object types whose objects can be saved, as [`ObjectTypes!`] builds it: `()` is
/// the empty list, and `(Head, Tail)` is the object type `Head` followed by the list `Tail`.
///
/// Every component of every object type of the list implements [`serde::Serialize`].
pub trait SavedObjectTypes: sealed::Sealed {
    /// Appends every object type of the list to `listed`, in the order of the list. It fails
    /// at the first one that `container` wasn't built to store.
    #[doc(hidden)]
    fn list(
        container: &Container,
        listed: &mut Vec<ListedObjectType>,
    ) -> Result<(), ObjectTypeNotStored>;

    /// Adds an entry to `map` for every object type of the list: its objects under its name.
    ///
    /// `locked` has the objects of the list's object types, in the order of the list.
    #[doc(hidden)]
    fn save_entries<M: SerializeMap>(
        locked: &[LockedObjectContainer<'_>],
        map: &mut M,
    ) -> Result<(), M::Error>;
}

/// One object type of a list, as a container stores it.
pub struct ListedObjectType {
    /// Names the object container of the object type.
    index: ObjectContainerIndex,
    /// The name its objects are saved under.
    name: &'static str,
    /// Its name as `std::any::type_name` gives it.
    type_name: &'static str,
}

impl SavedObjectTypes for () {
    fn list(
        _container: &Container,
        _listed: &mut Vec<ListedObjectType>,
    ) -> Result<(), ObjectTypeNotStored> {
        Ok(())
    }

    fn save_entries<M: SerializeMap>(
        _locked: &[LockedObjectContainer<'_>],
        _map: &mut M,
    ) -> Result<(), M::Error> {
        Ok(())
    }
}

impl<Head, Tail> SavedObjectTypes for (Head, Tail)
where
    Head: Object,
    Head::ComponentContainers: SavedComponentContainers,
    Tail: SavedObjectTypes,
{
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

    fn save_entries<M: SerializeMap>(
        locked: &[LockedObjectContainer<'_>],
        map: &mut M,
    ) -> Result<(), M::Error> {
        let (head, tail) = locked
            .split_first()
            .expect("the objects of every object type of the list are locked");
        let objects: &dyn Any = &*head.objects;
        let objects = objects
            .downcast_ref::<Objects<Head::ComponentContainers>>()
            .expect("the objects are those of the object type at their place in the list");

        map.serialize_entry(
            Head::NAME,
            &SavedObjects {
                object_container: head.index,
                indices: objects.object_indices(),
                components: Columns {
                    component_containers: objects.component_containers(),
                    names: Head::COMPONENT_NAMES,
                },
            },
        )?;

        Tail::save_entries(tail, map)
    }
}

/// The component containers of an object type whose objects can be saved: every component
/// type implements [`serde::Serialize`].
pub trait SavedComponentContainers: ComponentContainers {
    /// Adds an entry to `map` for every component container: under its name the components
    /// it stores, in the order of their positions.
    ///
    /// `names` has the name of every component container, in the order of their ids.
    #[doc(hidden)]
    fn save_columns<M: SerializeMap>(
        &self,
        names: &[&'static str],
        map: &mut M,
    ) -> Result<(), M::Error>;
}

impl SavedComponentContainers for () {
    fn save_columns<M: SerializeMap>(
        &self,
        _names: &[&'static str],
        _map: &mut M,
    ) -> Result<(), M::Error> {
        Ok(())
    }
}

impl<Head, Tail> SavedComponentContainers for (ComponentContainer<Head>, Tail)
where
    Head: Serialize + Send + Sync + 'static,
    Tail: SavedComponentContainers,
{
    fn save_columns<M: SerializeMap>(
        &self,
        names: &[&'static str],
        map: &mut M,
    ) -> Result<(), M::Error> {
        let (name, names) = names
            .split_first()
            .expect("every component container has a name");
        map.serialize_entry(name, self.0.as_slice())?;

        self.1.save_columns(names, map)
    }
}

/// The objects of one object type as they are saved.
#[derive(Serialize)]
#[serde(rename = "Objects", bound = "C: SavedComponentContainers")]
struct SavedObjects<'a, C> {
    /// The position of the object type among those of the container, which the indices of
    /// its objects hold.
    object_container: ObjectContainerIndex,
    indices: &'a ObjectIndices,
    components: Columns<'a, C>,
}

/// Component containers as they are saved: a map from the name of each to its components.
struct Columns<'a, C> {
    component_containers: &'a C,
    /// The name of every component container, in the order of their ids.
    names: &'static [&'static str],
}

impl<C: SavedComponentContainers> Serialize for Columns<'_, C> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.names.len()))?;
        self.component_containers
            .save_columns(self.names, &mut map)?;

        map.end()
    }
}

/// The objects of the object types of the list `L`, as serde can serialize them. They are
/// locked for reading until this value is dropped, so that it is saved as the objects were at
/// one moment.
///
/// [`Container::objects_to_save_blocking`] returns it.
///
/// # Saved form
///
/// A map with an entry for each object type of the list, under the name of its struct. An
/// entry has:
///
/// - `object_container`: the position of the object type among those of the container, which
///   the [indices](crate::ObjectIndex) of its objects hold.
/// - `indices`: the indices of the objects, as a slot map of `bytifex-utils` is saved. It
///   lists the objects in the order of their positions.
/// - `components`: for each field of the struct, under the name of the field, the components
///   of all objects in the order of their positions.
///
/// In JSON, two rocks, and between their slots the slot of one that was removed:
///
/// ```json
/// {"Rock":{"object_container":0,
///          "indices":{"versions":[1,2,1],"objects":[[0,null],[2,null]]},
///          "components":{"position":[7.5,1.0],"size":[2,3]}}}
/// ```
///
/// When a component last changed is not saved.
pub struct ObjectsToSave<'a, L> {
    /// The objects of each object type of `L`, in the order of the list.
    locked: Vec<LockedObjectContainer<'a>>,
    /// The task guard, which has no session while this borrows it.
    _guard: PhantomData<&'a mut TaskGuard>,
    _object_types: PhantomData<fn() -> L>,
}

impl<L: SavedObjectTypes> Serialize for ObjectsToSave<'_, L> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.locked.len()))?;
        L::save_entries(&self.locked, &mut map)?;

        map.end()
    }
}

impl Container {
    /// Locks the object types of the list `L` for reading, and returns their objects as a
    /// value that serde can serialize. It applies the queued operations first, as
    /// [`apply_pending_blocking`](Self::apply_pending_blocking) does; what is queued after
    /// that is not saved.
    ///
    /// It waits until no thread writes an object type of the list. Like
    /// [`add_blocking`](Self::add_blocking) it takes `guard` by `&mut`, so that the guard
    /// can't have a session.
    ///
    /// It fails if the container wasn't built to store an object type of the list. Nothing is
    /// locked then.
    ///
    /// ```
    /// use nalfecs::{Container, ObjectTypes, TaskGuard};
    ///
    /// #[derive(serde::Serialize)]
    /// pub struct Position(pub f32);
    ///
    /// #[nalfecs::object]
    /// pub struct Rock {
    ///     position: Position,
    /// }
    ///
    /// let container = Container::builder().with_container_of::<Rock>().build();
    /// let mut guard = TaskGuard::new();
    /// container.add_blocking(&mut guard, Rock { position: Position(7.5) }).unwrap();
    ///
    /// let objects = container.objects_to_save_blocking::<ObjectTypes![Rock]>(&mut guard)?;
    /// let json = serde_json::to_string(&objects).unwrap();
    /// assert!(json.contains(r#""components":{"position":[7.5]}"#));
    /// # Ok::<(), nalfecs::ObjectTypeNotStored>(())
    /// ```
    ///
    /// # Panics
    ///
    /// If the list has an object type twice, or two object types whose structs have the same
    /// name, or if the current thread is applying queued operations.
    #[track_caller]
    pub fn objects_to_save_blocking<'a, L: SavedObjectTypes>(
        &'a self,
        guard: &'a mut TaskGuard,
    ) -> Result<ObjectsToSave<'a, L>, ObjectTypeNotStored> {
        apply_scope::assert_not_applying(
            "`objects_to_save_blocking` can't be called",
            "e.g. in the `Drop` of a removed component",
        );

        let mut listed = Vec::new();
        L::list(self, &mut listed)?;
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

        self.apply_pending_blocking(guard);

        // Locked in the order of the object containers, as sessions lock them: two threads
        // that lock in different orders can wait for each other forever, when writers wait in
        // between.
        let mut places: Vec<usize> = (0..listed.len()).collect();
        places.sort_unstable_by_key(|place| listed[*place].index);
        let mut locked: Vec<Option<LockedObjectContainer<'a>>> =
            listed.iter().map(|_| None).collect();
        for place in places {
            let index = listed[place].index;
            let object_container = &self.shared().object_containers[index.position()];
            locked[place] = Some(LockedObjectContainer {
                index,
                objects: object_container.objects().read(),
            });
        }

        Ok(ObjectsToSave {
            locked: locked.into_iter().flatten().collect(),
            _guard: PhantomData,
            _object_types: PhantomData,
        })
    }
}

mod sealed {
    pub trait Sealed {}

    impl Sealed for () {}
    impl<Head, Tail: Sealed> Sealed for (Head, Tail) {}
}
