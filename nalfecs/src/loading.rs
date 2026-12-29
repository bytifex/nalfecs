use std::{any::Any, fmt, marker::PhantomData};

use parking_lot::RwLockWriteGuard;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error, IgnoredAny, MapAccess, Visitor},
};

use crate::{
    ComponentContainer, ComponentContainers, Container, Object, ObjectContainerIndex,
    ObjectTypeNotStored, TaskGuard,
    apply_scope::{self, ApplyScope},
    object_container::{ErasedObjects, ObjectIndices, Objects},
    object_types::{self, ListedObjectType, ObjectTypeList},
    tick::Tick,
};

/// A list of object types whose objects can be loaded: every component of every object type
/// of the list implements [`serde::Deserialize`] and borrows nothing from what it is loaded
/// from.
pub trait LoadedObjectTypes: ObjectTypeList {
    /// What is loaded of each object type of the list, nested like the list.
    #[doc(hidden)]
    type Objects: Default;

    /// If the list has an object type with the name `name`, takes the next value of `map` as
    /// the objects of that object type, and returns `true`. It fails if `objects` has them
    /// already.
    #[doc(hidden)]
    fn load_entry<'de, A: MapAccess<'de>>(
        objects: &mut Self::Objects,
        name: &str,
        map: &mut A,
    ) -> Result<bool, A::Error>;

    /// Fails if the objects of an object type were saved when the object type had another
    /// object container than it has now.
    ///
    /// `listed` has the object types of the list as their container stores them, in the
    /// order of the list.
    #[doc(hidden)]
    fn check_object_containers(
        objects: &Self::Objects,
        listed: &[ListedObjectType],
    ) -> Result<(), LoadError>;

    /// Replaces the stored objects of every object type of the list with what `objects` has
    /// of it.
    ///
    /// `locked` has the objects that `container` stores of the list's object types, in the
    /// order of the list.
    #[doc(hidden)]
    fn replace(
        objects: Self::Objects,
        locked: &mut [WriteLockedObjects<'_>],
        container: &Container,
    );
}

/// The objects of one object type, locked for writing.
pub struct WriteLockedObjects<'a> {
    objects: RwLockWriteGuard<'a, dyn ErasedObjects>,
}

impl LoadedObjectTypes for () {
    type Objects = ();

    fn load_entry<'de, A: MapAccess<'de>>(
        _objects: &mut Self::Objects,
        _name: &str,
        _map: &mut A,
    ) -> Result<bool, A::Error> {
        Ok(false)
    }

    fn check_object_containers(
        _objects: &Self::Objects,
        _listed: &[ListedObjectType],
    ) -> Result<(), LoadError> {
        Ok(())
    }

    fn replace(
        _objects: Self::Objects,
        _locked: &mut [WriteLockedObjects<'_>],
        _container: &Container,
    ) {
    }
}

impl<Head, Tail> LoadedObjectTypes for (Head, Tail)
where
    Head: Object,
    Head::ComponentContainers: LoadedComponentContainers,
    Tail: LoadedObjectTypes,
{
    /// `None` for an object type that the save has no objects of.
    type Objects = (Option<LoadedObjectsOf<Head>>, Tail::Objects);

    fn load_entry<'de, A: MapAccess<'de>>(
        objects: &mut Self::Objects,
        name: &str,
        map: &mut A,
    ) -> Result<bool, A::Error> {
        if name != Head::NAME {
            return Tail::load_entry(&mut objects.1, name, map);
        }
        if objects.0.is_some() {
            return Err(A::Error::duplicate_field(Head::NAME));
        }
        objects.0 = Some(map.next_value()?);

        Ok(true)
    }

    fn check_object_containers(
        objects: &Self::Objects,
        listed: &[ListedObjectType],
    ) -> Result<(), LoadError> {
        let (head, tail) = listed
            .split_first()
            .expect("every object type of the list is listed");
        if let Some(loaded) = &objects.0
            && loaded.object_container != head.index
        {
            return Err(LoadError::SavedInAnotherObjectContainer {
                object_type: head.type_name,
                saved_in: loaded.object_container,
                stored_in: head.index,
            });
        }

        Tail::check_object_containers(&objects.1, tail)
    }

    fn replace(
        objects: Self::Objects,
        locked: &mut [WriteLockedObjects<'_>],
        container: &Container,
    ) {
        let (head, tail) = locked
            .split_first_mut()
            .expect("the objects of every object type of the list are locked");
        let stored: &mut dyn Any = &mut *head.objects;
        let stored = stored
            .downcast_mut::<Objects<Head::ComponentContainers>>()
            .expect("the objects are those of the object type at their place in the list");
        // Without tracked components, nothing records the tick.
        let tick = if Head::TRACKED_COMPONENT_CONTAINERS.is_empty() {
            0
        } else {
            container.shared().clock.next()
        };

        let (indices, component_containers) = match objects.0 {
            Some(loaded) => (loaded.indices, loaded.component_containers),
            None => Default::default(),
        };
        stored.replace(indices, tick, |stored| {
            stored.replace_with(component_containers, tick);
        });

        Tail::replace(objects.1, tail, container);
    }
}

/// The component containers of an object type whose objects can be loaded: every component
/// type implements [`serde::Deserialize`] and borrows nothing from what it is loaded from.
pub trait LoadedComponentContainers: ComponentContainers {
    /// Takes the next value of `map` as the components of the component container with the
    /// given id, which they replace. Without such a component container the value is
    /// skipped.
    #[doc(hidden)]
    fn load_column<'de, A: MapAccess<'de>>(
        &mut self,
        id: usize,
        map: &mut A,
    ) -> Result<(), A::Error>;

    /// The first component container that doesn't store `len` components: its name, and the
    /// number of components it stores.
    ///
    /// `names` has the name of every component container, in the order of their ids.
    #[doc(hidden)]
    fn first_of_another_len(
        &self,
        len: usize,
        names: &[&'static str],
    ) -> Option<(&'static str, usize)>;

    /// Replaces the components of every component container with those of the same one in
    /// `loaded`. They count as changed at `tick`.
    #[doc(hidden)]
    fn replace_with(&mut self, loaded: Self, tick: Tick);
}

impl LoadedComponentContainers for () {
    fn load_column<'de, A: MapAccess<'de>>(
        &mut self,
        _id: usize,
        map: &mut A,
    ) -> Result<(), A::Error> {
        map.next_value::<IgnoredAny>()?;

        Ok(())
    }

    fn first_of_another_len(
        &self,
        _len: usize,
        _names: &[&'static str],
    ) -> Option<(&'static str, usize)> {
        None
    }

    fn replace_with(&mut self, _loaded: Self, _tick: Tick) {}
}

impl<Head, Tail> LoadedComponentContainers for (ComponentContainer<Head>, Tail)
where
    Head: DeserializeOwned + Send + Sync + 'static,
    Tail: LoadedComponentContainers,
{
    fn load_column<'de, A: MapAccess<'de>>(
        &mut self,
        id: usize,
        map: &mut A,
    ) -> Result<(), A::Error> {
        match id.checked_sub(1) {
            None => {
                self.0 = ComponentContainer::from(map.next_value::<Vec<Head>>()?);

                Ok(())
            }
            Some(id_in_tail) => self.1.load_column(id_in_tail, map),
        }
    }

    fn first_of_another_len(
        &self,
        len: usize,
        names: &[&'static str],
    ) -> Option<(&'static str, usize)> {
        let (name, names) = names
            .split_first()
            .expect("every component container has a name");
        let own_len = self.0.as_slice().len();
        if own_len != len {
            return Some((name, own_len));
        }

        self.1.first_of_another_len(len, names)
    }

    fn replace_with(&mut self, loaded: Self, tick: Tick) {
        self.0.replace_with(loaded.0, tick);
        self.1.replace_with(loaded.1, tick);
    }
}

/// The objects of the object type `T` as they were saved.
///
/// Every component container has the components of as many objects as there are indices.
pub struct LoadedObjectsOf<T: Object> {
    /// Named the object container of the object type when the objects were saved.
    object_container: ObjectContainerIndex,
    indices: ObjectIndices,
    component_containers: T::ComponentContainers,
}

impl<'de, T> Deserialize<'de> for LoadedObjectsOf<T>
where
    T: Object,
    T::ComponentContainers: LoadedComponentContainers,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let UncheckedObjects {
            object_container,
            indices,
            components: Columns(component_containers),
        } = UncheckedObjects::<T>::deserialize(deserializer)?;

        let len = indices.len();
        if let Some((name, other_len)) =
            component_containers.first_of_another_len(len, T::COMPONENT_NAMES)
        {
            return Err(D::Error::custom(format_args!(
                "`{}` has the indices of {len} objects, but `{name}` of {other_len}",
                T::NAME
            )));
        }

        Ok(Self {
            object_container,
            indices,
            component_containers,
        })
    }
}

/// [`LoadedObjectsOf`] before the numbers of components are checked.
#[derive(Deserialize)]
#[serde(
    rename = "Objects",
    bound = "T: Object, T::ComponentContainers: LoadedComponentContainers"
)]
struct UncheckedObjects<T: Object> {
    object_container: ObjectContainerIndex,
    indices: ObjectIndices,
    components: Columns<T>,
}

/// The component containers of the object type `T` as they were saved: a map from the name of
/// each to its components.
struct Columns<T: Object>(T::ComponentContainers);

impl<'de, T> Deserialize<'de> for Columns<T>
where
    T: Object,
    T::ComponentContainers: LoadedComponentContainers,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ColumnsVisitor(PhantomData))
    }
}

struct ColumnsVisitor<T>(PhantomData<fn() -> T>);

impl<'de, T> Visitor<'de> for ColumnsVisitor<T>
where
    T: Object,
    T::ComponentContainers: LoadedComponentContainers,
{
    type Value = Columns<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(
            formatter,
            "a map from the names of the fields of `{}` to their components",
            T::NAME
        )
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let names = T::COMPONENT_NAMES;
        let mut component_containers = T::ComponentContainers::default();
        let mut is_loaded = vec![false; names.len()];

        while let Some(name) = map.next_key::<String>()? {
            let Some(id) = names.iter().position(|known| *known == name) else {
                map.next_value::<IgnoredAny>()?;
                continue;
            };
            if std::mem::replace(&mut is_loaded[id], true) {
                return Err(A::Error::duplicate_field(names[id]));
            }
            component_containers.load_column(id, &mut map)?;
        }

        if let Some(id) = is_loaded.iter().position(|is_loaded| !is_loaded) {
            return Err(A::Error::missing_field(names[id]));
        }

        Ok(Columns(component_containers))
    }
}

/// The objects of the object types of the list `L` as they were saved, which serde can
/// deserialize from what an [`ObjectsToSave`](crate::ObjectsToSave) was serialized to.
/// [`Container::load_blocking`] stores them.
///
/// Deserializing takes these differences from the list `L`:
///
/// - An object type or a field that the list doesn't have is skipped.
/// - An object type of the list that is missing is taken as one without objects.
///
/// It fails if a field of an object type is missing, if an object type or a field is given
/// twice, or if what is given of an object type can't be its objects: e.g. if it has more
/// indices than components of a field.
pub struct LoadedObjects<L: LoadedObjectTypes> {
    objects: L::Objects,
}

/// The type of the [`LoadedObjects`](struct@crate::LoadedObjects) of a list of object types,
/// for the places where the type has to be written, such as a field.
///
/// It takes what [`ObjectTypes!`](crate::ObjectTypes) takes: `LoadedObjects![Rock, Enemy]` is
/// the type `LoadedObjects<ObjectTypes![Rock, Enemy]>`.
///
/// Written out like that, the type is deeply nested, and clippy's `type_complexity` lint
/// reports it from three object types on. It doesn't report a type that this macro names as a
/// whole. It still does where the macro is inside another type, as in `&LoadedObjects![..]`
/// or `Option<LoadedObjects![..]>`: name the list with a type alias there.
///
/// ```
/// # #[derive(serde::Deserialize)]
/// # pub struct Position(pub f32);
/// # #[nalfecs::object]
/// # pub struct Rock { position: Position }
/// # #[nalfecs::object]
/// # pub struct Enemy { position: Position }
/// use nalfecs::LoadedObjects;
///
/// #[derive(serde::Deserialize)]
/// struct Save {
///     score: u32,
///     objects: LoadedObjects![Rock, Enemy],
/// }
///
/// let save: Save = serde_json::from_str(r#"{"score":12,"objects":{}}"#).unwrap();
/// # let _ = (save.score, save.objects);
/// ```
#[macro_export]
macro_rules! LoadedObjects {
    ($($object_types:tt)*) => {
        $crate::LoadedObjects<$crate::ObjectTypes![$($object_types)*]>
    };
}

impl<'de, L: LoadedObjectTypes> Deserialize<'de> for LoadedObjects<L> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ObjectsVisitor(PhantomData))
    }
}

struct ObjectsVisitor<L>(PhantomData<fn() -> L>);

impl<'de, L: LoadedObjectTypes> Visitor<'de> for ObjectsVisitor<L> {
    type Value = LoadedObjects<L>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a map from the names of object types to their objects")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut objects = L::Objects::default();
        while let Some(name) = map.next_key::<String>()? {
            if !L::load_entry(&mut objects, &name, &mut map)? {
                map.next_value::<IgnoredAny>()?;
            }
        }

        Ok(LoadedObjects { objects })
    }
}

/// Why [`Container::load_blocking`] stored nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoadError {
    /// The container wasn't built to store an object type of the list.
    ObjectTypeNotStored(ObjectTypeNotStored),
    /// The objects of an object type were saved when the object type had another position
    /// among those of its container. A saved [`ObjectIndex`](crate::ObjectIndex) holds that
    /// position, so the loaded ones would refer to objects of another type.
    #[non_exhaustive]
    SavedInAnotherObjectContainer {
        /// The name of the object type, as `std::any::type_name` gives it.
        object_type: &'static str,
        /// The object container of the object type when its objects were saved.
        saved_in: ObjectContainerIndex,
        /// The object container of the object type now.
        stored_in: ObjectContainerIndex,
    },
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ObjectTypeNotStored(error) => error.fmt(f),
            Self::SavedInAnotherObjectContainer {
                object_type,
                saved_in,
                stored_in,
            } => write!(
                f,
                "the objects of `{object_type}` were saved when it was object type {} of its \
                 container, and it is object type {} of this one: the container must be built \
                 with the object types in the order they had then",
                saved_in.position(),
                stored_in.position()
            ),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ObjectTypeNotStored(error) => Some(error),
            Self::SavedInAnotherObjectContainer { .. } => None,
        }
    }
}

impl From<ObjectTypeNotStored> for LoadError {
    fn from(error: ObjectTypeNotStored) -> Self {
        Self::ObjectTypeNotStored(error)
    }
}

impl Container {
    /// Replaces the objects of every object type of the list `L` with the loaded ones. Each
    /// loaded object has the index it was saved with.
    ///
    /// - The objects that were stored are removed first, as
    ///   [`remove_later`](Self::remove_later) removes them.
    /// - An object type that `loaded` has no objects of is left without objects.
    /// - Every loaded object counts as added, and its tracked components as changed.
    ///
    /// It applies the queued operations first, as
    /// [`apply_pending_blocking`](Self::apply_pending_blocking) does. What is queued after
    /// that is applied to the loaded objects.
    ///
    /// It waits until no session reads an object type of the list, and then holds all of them
    /// locked for writing at once: no session sees some of them loaded and others not. Like
    /// [`add_blocking`](Self::add_blocking) it takes `guard` by `&mut`, so that the guard
    /// can't have a session.
    ///
    /// It fails, and changes nothing, if the container wasn't built to store an object type
    /// of the list, or if an object type had another position among those of its container
    /// when its objects were saved.
    ///
    /// ```
    /// use nalfecs::{Container, LoadedObjects, ObjectTypes, TaskGuard};
    ///
    /// #[derive(serde::Serialize, serde::Deserialize)]
    /// pub struct Position(pub f32);
    ///
    /// #[nalfecs::object]
    /// pub struct Rock {
    ///     position: Position,
    /// }
    ///
    /// type Saved = ObjectTypes![Rock];
    ///
    /// let container = Container::builder().with_container_of::<Rock>().build();
    /// let mut guard = TaskGuard::new();
    /// container.add_blocking(&mut guard, Rock { position: Position(7.5) }).unwrap();
    /// let objects = container.objects_to_save_blocking::<Saved>(&mut guard)?;
    /// let json = serde_json::to_string(&objects).unwrap();
    /// drop(objects);
    ///
    /// let restored = Container::builder().with_container_of::<Rock>().build();
    /// let loaded: LoadedObjects<Saved> = serde_json::from_str(&json).unwrap();
    /// restored.load_blocking(&mut guard, loaded)?;
    ///
    /// let objects = restored.objects_to_save_blocking::<Saved>(&mut guard)?;
    /// assert_eq!(serde_json::to_string(&objects).unwrap(), json);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Panics
    ///
    /// If the list has an object type twice, or two object types with the same name, or if the
    /// current thread is applying queued operations.
    #[track_caller]
    pub fn load_blocking<L: LoadedObjectTypes>(
        &self,
        guard: &mut TaskGuard,
        loaded: LoadedObjects<L>,
    ) -> Result<(), LoadError> {
        apply_scope::assert_not_applying(
            "`load_blocking` can't be called",
            "e.g. in the `Drop` of a removed component",
        );

        let listed = object_types::listed::<L>(self)?;
        L::check_object_containers(&loaded.objects, &listed)?;

        self.apply_pending_blocking(guard);

        // The components of the replaced objects are dropped below, with the object types
        // locked for writing. The mark makes what would wait for one of those locks forever
        // panic instead, as it does in a queued operation.
        let _scope = ApplyScope::enter();
        let mut locked = object_types::lock_each(self, &listed, |_index, object_container| {
            WriteLockedObjects {
                objects: object_container.objects().write(),
            }
        });
        L::replace(loaded.objects, &mut locked, self);

        for locked in locked {
            // The threads that waited meanwhile come before any thread that arrives later.
            RwLockWriteGuard::unlock_fair(locked.objects);
        }

        Ok(())
    }
}
