use std::{any::Any, marker::PhantomData};

use serde::{Serialize, Serializer, ser::SerializeMap};

use crate::{
    ComponentContainer, ComponentContainers, Container, Object, ObjectContainerIndex,
    ObjectTypeNotStored, TaskGuard, apply_scope,
    object_container::{ErasedObjects, ObjectIndices, Objects},
    object_types::{self, ObjectTypeList},
    view_descriptors::LockedObjectContainer,
};

/// A list of object types whose objects can be saved: every component of every object type
/// of the list implements [`serde::Serialize`].
pub trait SavedObjectTypes: ObjectTypeList {
    /// Adds an entry to `map` for every object type of the list: its objects under its name.
    ///
    /// `locked` has the objects of the list's object types, in the order of the list.
    #[doc(hidden)]
    fn save_entries<M: SerializeMap>(
        locked: &[LockedObjectContainer<'_>],
        map: &mut M,
    ) -> Result<(), M::Error>;
}

impl SavedObjectTypes for () {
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
/// A map with an entry for each object type of the list, under its name. An entry has:
///
/// - `object_container`: the position of the object type among those of the container, which
///   the [indices](crate::ObjectIndex) of its objects hold.
/// - `indices`: the indices of the objects, as a slot map of `bytifex-utils` is saved. It
///   lists the objects in the order of their positions.
/// - `components`: for each field of the struct, under the name of the field, the components
///   of all objects in the order of their positions.
///
/// The names are those of the struct and of its fields, unless
/// [`#[nalfecs::object]`](macro@crate::object) is given others.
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
    /// If the list has an object type twice, or two object types with the same name, or if the
    /// current thread is applying queued operations.
    #[track_caller]
    pub fn objects_to_save_blocking<'a, L: SavedObjectTypes>(
        &'a self,
        guard: &'a mut TaskGuard,
    ) -> Result<ObjectsToSave<'a, L>, ObjectTypeNotStored> {
        apply_scope::assert_not_applying(
            "`objects_to_save_blocking` can't be called",
            "e.g. in the `Drop` of a removed component",
        );

        let listed = object_types::listed::<L>(self)?;
        self.apply_pending_blocking(guard);
        let locked = object_types::lock_each(self, &listed, |index, object_container| {
            LockedObjectContainer {
                index,
                objects: object_container.objects().read(),
            }
        });

        Ok(ObjectsToSave {
            locked,
            _guard: PhantomData,
            _object_types: PhantomData,
        })
    }
}
