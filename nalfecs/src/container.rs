use std::{
    any::{Any, TypeId},
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    sync::Arc,
};

use crate::{
    ComponentList, ComponentTypes, ContainerBuilder, Object, ObjectContainerIndex, ObjectIndex,
    ObjectRemovals, ObjectTypeNotStored, Session, TaskGuard, UnknownObjectType, ViewDescriptor,
    ViewDescriptors, ViewRemovals, WouldBlock,
    add_object::AddObject,
    apply_scope::{self, ApplyScope},
    bulk_update::{self, BulkUpdate},
    chunks_mut::ChunkMut,
    object_container::{ObjectContainer, ObjectContainerOf},
    pending::{PendingQueue, RemoveObject},
    tick::ChangeClock,
    view::WhenLocked,
    view_descriptors::Locked,
};

pub(crate) type ObjectContainers = [Box<dyn ObjectContainer>];

/// The hasher of a map whose keys are `TypeId`s: the hash of a key is what the key writes.
///
/// A `TypeId` is a hash already and writes itself as one `u64`. The standard hasher would
/// hash that again, which took 12 ns per lookup where this takes 2 (rustc 1.100.1).
#[derive(Default)]
struct TypeIdHasher {
    hash: u64,
}

impl Hasher for TypeIdHasher {
    /// For a key that writes itself in another way than one `u64`.
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.hash = self.hash.rotate_left(8) ^ u64::from(*byte);
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.hash = value;
    }

    fn finish(&self) -> u64 {
        self.hash
    }
}

/// What the handles of one container share.
pub(crate) struct ContainerShared {
    /// One object container per object type. An `ObjectContainerIndex` names the one at its
    /// position.
    pub(crate) object_containers: Vec<Box<dyn ObjectContainer>>,
    object_container_indices_by_type:
        HashMap<TypeId, ObjectContainerIndex, BuildHasherDefault<TypeIdHasher>>,
    /// The container's queued operations, in an `Arc` of their own so that they can be referred
    /// to without the rest of what is shared.
    pub(crate) pending: Arc<PendingQueue>,
    pub(crate) clock: ChangeClock,
}

impl ContainerShared {
    /// The index of the object container that stores objects of type `T`, if there is one.
    pub(crate) fn object_container_index_of<T: Object>(&self) -> Option<ObjectContainerIndex> {
        self.object_container_indices_by_type
            .get(&TypeId::of::<ObjectContainerOf<T>>())
            .copied()
    }
}

/// Stores objects of the object types it was built with. A clone is another handle to the same
/// objects.
#[derive(Clone)]
pub struct Container {
    shared: Arc<ContainerShared>,
}

impl ObjectIndex {
    /// The same index with the object type `T`, or `None` if the index is not of an object of
    /// type `T` in `container`, which is the container that the index is from.
    ///
    /// It tells the type only: the object may have been removed.
    pub fn typed<T: Object>(self, container: &Container) -> Option<ObjectIndex<T>> {
        let of_type = container.shared.object_container_index_of::<T>()?;

        (self.object_container_index == of_type).then(|| self.cast())
    }
}

impl Container {
    /// A builder for a container, which is given the object types that the container stores.
    pub fn builder() -> ContainerBuilder {
        ContainerBuilder::default()
    }

    /// A container that stores objects in `object_containers`, which must be of different
    /// types.
    pub(crate) fn new(object_containers: Vec<Box<dyn ObjectContainer>>) -> Self {
        let object_container_indices_by_type = object_containers
            .iter()
            .enumerate()
            .map(|(position, object_container)| {
                let object_container: &dyn Any = object_container.as_ref();

                (
                    object_container.type_id(),
                    ObjectContainerIndex::new(position),
                )
            })
            .collect();

        Container {
            shared: Arc::new(ContainerShared {
                object_containers,
                object_container_indices_by_type,
                pending: Arc::default(),
                clock: ChangeClock::default(),
            }),
        }
    }

    /// Creates a view descriptor for a list of component types, e.g.
    /// `component_types!(Position, Health)`.
    pub fn view_descriptor<L: ComponentList>(
        &self,
        _component_types: ComponentTypes<L>,
    ) -> ViewDescriptor<L> {
        ViewDescriptor::new(&self.shared)
    }

    /// What the handles of the container share.
    pub(crate) fn shared(&self) -> &ContainerShared {
        &self.shared
    }

    /// Starts a [`Session`] of `guard` that reads what `descriptors` name: one view
    /// descriptor, or a list of them as [`view_descriptors!`](macro@crate::view_descriptors) builds
    /// it. The session's views are read from [`Session::views`].
    ///
    /// It locks every object type that a descriptor covers for reading, each of them once. It waits
    /// for an object type that a thread is writing, or is waiting to write, e.g. in
    /// [`add_blocking`](Self::add_blocking): sessions don't keep writers out forever.
    ///
    /// # Panics
    ///
    /// If the current thread is applying queued operations, or if a descriptor was created by
    /// another container.
    #[inline(always)]
    #[track_caller]
    pub fn enter_blocking<'a, D: ViewDescriptors>(
        &'a self,
        guard: &'a mut TaskGuard,
        descriptors: D,
    ) -> Session<'a, D> {
        let locking = Session::prepare(self, guard, &descriptors, WhenLocked::Wait);
        // The locks are collected here and the session is built from them in one expression,
        // in the caller's place: `enter_blocking` is always inlined. A function that returned the
        // finished session moved the locks twice.
        let mut locked = Locked::default();
        if let Err(WouldBlock) = descriptors.lock(&locking, &mut locked) {
            unreachable!("waiting for a lock doesn't fail");
        }

        Session::new(self, guard, descriptors, locked)
    }

    /// Like [`enter_blocking`](Self::enter_blocking), but fails instead of waiting, and then holds
    /// no lock.
    #[inline(always)]
    #[track_caller]
    pub fn try_enter<'a, D: ViewDescriptors>(
        &'a self,
        guard: &'a mut TaskGuard,
        descriptors: D,
    ) -> Result<Session<'a, D>, WouldBlock> {
        let locking = Session::prepare(self, guard, &descriptors, WhenLocked::GiveUp);
        let mut locked = Locked::default();
        descriptors.lock(&locking, &mut locked)?;

        Ok(Session::new(self, guard, descriptors, locked))
    }

    /// # Panics
    ///
    /// If `descriptor` was created by another container.
    #[track_caller]
    fn assert_created<L>(&self, descriptor: &ViewDescriptor<L>) {
        assert!(
            Arc::ptr_eq(&self.shared, &descriptor.container),
            "the view descriptor was created by another container"
        );
    }

    /// Stores `object` and returns its index. It waits until no session reads the object's
    /// type; the sessions that would start meanwhile wait behind it.
    ///
    /// It takes `guard` by `&mut`, so that the guard can't have a session: it would wait
    /// forever for a session that reads the object's type. In a session, use
    /// [`Session::add_later`].
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    ///
    /// # Panics
    ///
    /// If the current thread is applying queued operations; use
    /// [`add_later`](Self::add_later) there.
    #[track_caller]
    pub fn add_blocking<T: Object>(
        &self,
        _guard: &mut TaskGuard,
        object: T,
    ) -> Result<ObjectIndex<T>, UnknownObjectType<T>> {
        apply_scope::assert_not_applying("`add_blocking` can't be called", "use `add_later` there");

        let Some((object_container_index, object_container)) = self.object_container_of::<T>()
        else {
            return Err(UnknownObjectType { object });
        };

        let mut objects = object_container.objects.write();
        // Without tracked components, nothing records the tick.
        let tick = if T::TRACKED_COMPONENT_CONTAINERS.is_empty() {
            0
        } else {
            self.shared.clock.next()
        };
        let index = objects.add(object.into_components(), tick);
        // The threads that waited meanwhile come before any thread that arrives later.
        parking_lot::RwLockWriteGuard::unlock_fair(objects);

        Ok(ObjectIndex::new(object_container_index, index))
    }

    /// Stores every object of `objects`, and calls `added` with the index of each one right
    /// after it is stored. It locks the object type once for all of them, which makes it
    /// faster than an [`add_blocking`](Self::add_blocking) per object.
    ///
    /// Like `add_blocking`, it waits until no session reads the object type, and takes `guard` by
    /// `&mut` so that the guard can't have one.
    ///
    /// `objects` and `added` run while the object type is locked for writing, so entering a
    /// session in them panics, and so does `add_blocking`.
    ///
    /// It fails if the container wasn't built to store objects of type `T`. Nothing is
    /// stored then, and `objects` is dropped as it was given.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard};
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// let bullets = (0..100).map(|x| Bullet { position: Position(x as f32) });
    ///
    /// let mut indices = Vec::new();
    /// container.add_many_blocking(&mut guard, bullets, |index| indices.push(index))?;
    /// assert_eq!(indices.len(), 100);
    /// # Ok::<(), nalfecs::ObjectTypeNotStored>(())
    /// ```
    ///
    /// # Panics
    ///
    /// If the current thread is applying queued operations; use
    /// [`add_later`](Self::add_later) there.
    #[track_caller]
    pub fn add_many_blocking<T: Object>(
        &self,
        _guard: &mut TaskGuard,
        objects: impl IntoIterator<Item = T>,
        mut added: impl FnMut(ObjectIndex<T>),
    ) -> Result<(), ObjectTypeNotStored> {
        apply_scope::assert_not_applying(
            "`add_many_blocking` can't be called",
            "use `add_later` there",
        );

        let Some((object_container_index, object_container)) = self.object_container_of::<T>()
        else {
            return Err(ObjectTypeNotStored::of::<T>());
        };

        // The caller's code runs below with the object type locked for writing. The mark
        // makes what would wait for that lock forever panic instead, as it does in a queued
        // operation.
        let _scope = ApplyScope::enter();
        let objects = objects.into_iter();
        let mut stored = object_container.objects.write();
        // Without tracked components, nothing records the tick.
        let tick = if T::TRACKED_COMPONENT_CONTAINERS.is_empty() {
            0
        } else {
            self.shared.clock.next()
        };

        stored.reserve(objects.size_hint().0);
        for object in objects {
            let index = stored.add(object.into_components(), tick);
            added(ObjectIndex::new(object_container_index, index));
        }
        // The threads that waited meanwhile come before any thread that arrives later.
        parking_lot::RwLockWriteGuard::unlock_fair(stored);

        Ok(())
    }

    /// Queues `object` to be stored.
    ///
    /// `guard` is the caller's; see [`remove_later`](Self::remove_later) for what it is for.
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    pub fn add_later<T: Object + Send>(
        &self,
        guard: &TaskGuard,
        object: T,
    ) -> Result<(), UnknownObjectType<T>> {
        let operation = self.add_object(object)?;
        guard.buffer(&self.shared.pending, operation);
        Ok(())
    }

    /// The queued operation that stores `object`.
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    pub(crate) fn add_object<T: Object>(
        &self,
        object: T,
    ) -> Result<AddObject<T>, UnknownObjectType<T>> {
        match self.object_container_of::<T>() {
            Some((object_container_index, _object_container)) => {
                Ok(AddObject::new(object_container_index, object))
            }
            None => Err(UnknownObjectType { object }),
        }
    }

    /// The object container that stores objects of type `T`, with its index.
    fn object_container_of<T: Object>(
        &self,
    ) -> Option<(ObjectContainerIndex, &ObjectContainerOf<T>)> {
        let object_container_index = self.shared.object_container_index_of::<T>()?;
        let object_container: &dyn Any = self
            .shared
            .object_containers
            .get(object_container_index.position())?
            .as_ref();
        let object_container = object_container.downcast_ref::<ObjectContainerOf<T>>()?;

        Some((object_container_index, object_container))
    }

    /// Subscribes to the removals of the objects of type `T`.
    ///
    /// The receiver gets every object of type `T` whose removal is applied from now on,
    /// whoever queued it, and keeps them until it is [drained](ObjectRemovals::drain).
    /// Dropping the receiver ends the subscription.
    ///
    /// A removed object that has a subscriber is not dropped by its removal: the subscribers
    /// share it, and it is dropped when the last of them lets go of it. That costs an
    /// allocation for each such object.
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard};
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ship { position: Position }
    /// # let container = Container::builder().with_container_of::<Ship>().build();
    /// # let mut guard = TaskGuard::new();
    /// let ship = container
    ///     .add_blocking(&mut guard, Ship { position: Position(1.0) })
    ///     .unwrap();
    /// let mut removed_ships = container.subscribe_to_removals_of::<Ship>()?;
    ///
    /// container.remove_later(&guard, ship);
    /// container.apply_pending_blocking(&mut guard);
    ///
    /// for removed in removed_ships.drain() {
    ///     assert_eq!(removed.index(), ship);
    ///     assert_eq!(removed.object().position.0, 1.0);
    /// }
    /// # Ok::<(), nalfecs::ObjectTypeNotStored>(())
    /// ```
    pub fn subscribe_to_removals_of<T: Object>(
        &self,
    ) -> Result<ObjectRemovals<T>, ObjectTypeNotStored> {
        let (object_container_index, object_container) = self
            .object_container_of::<T>()
            .ok_or_else(ObjectTypeNotStored::of::<T>)?;

        Ok(ObjectRemovals::new(
            object_container_index,
            &object_container.removal_subscribers,
        ))
    }

    /// Subscribes to the removals of the objects that `descriptor` covers: those of every
    /// object type that has the components of its list.
    ///
    /// It is [`subscribe_to_removals_of`](Self::subscribe_to_removals_of) for several object
    /// types at once, with one receiver: the removed objects come in the order their removals
    /// are applied, whatever their types are, and their components of the list can be read.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Health(pub u32);
    /// # #[nalfecs::object]
    /// # pub struct Ship { position: Position, health: Health }
    /// # #[nalfecs::object]
    /// # pub struct Rock { position: Position }
    /// # let container = Container::builder()
    /// #     .with_container_of::<Ship>()
    /// #     .with_container_of::<Rock>()
    /// #     .build();
    /// # let mut guard = TaskGuard::new();
    /// # let ship = Ship { position: Position(1.0), health: Health(5) };
    /// # let ship = container.add_blocking(&mut guard, ship).unwrap();
    /// # let rock = container.add_blocking(&mut guard, Rock { position: Position(2.0) }).unwrap();
    /// let positions = container.view_descriptor(component_types!(Position));
    /// let mut removals = container.subscribe_to_removals(&positions);
    ///
    /// container.remove_later(&guard, rock);
    /// container.remove_later(&guard, ship);
    /// container.apply_pending_blocking(&mut guard);
    ///
    /// let mut removed = Vec::new();
    /// for object in removals.drain() {
    ///     let components!(position) = object.components();
    ///     removed.push((object.index(), position.0));
    /// }
    /// assert_eq!(removed, [(rock.into(), 2.0), (ship.into(), 1.0)]);
    /// ```
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container.
    #[track_caller]
    pub fn subscribe_to_removals<L: ComponentList>(
        &self,
        descriptor: &ViewDescriptor<L>,
    ) -> ViewRemovals<L> {
        self.assert_created(descriptor);

        ViewRemovals::new(descriptor.parts.iter().filter_map(|part| {
            let object_container = self
                .shared
                .object_containers
                .get(part.object_container_index.position())?;

            Some((
                part.object_container_index,
                object_container.removal_subscribers(),
            ))
        }))
    }

    /// Queues the removal of an object. An object that doesn't exist when the removal is
    /// applied is left out.
    ///
    /// The operation waits in `guard`, the caller's, behind what the task queued before, and
    /// reaches the container's queue when the guard hands it over: see [`TaskGuard`]. During
    /// a session of the guard this call doesn't compile, since the session has the guard. Use
    /// [`Session::remove_later`] there.
    ///
    /// When queued operations are applied is not specified, except that
    /// [`apply_pending_blocking`](Self::apply_pending_blocking) applies those that have reached the
    /// queue.
    pub fn remove_later(&self, guard: &TaskGuard, index: impl Into<ObjectIndex>) {
        let index = index.into();
        guard.buffer(&self.shared.pending, RemoveObject { index });
    }

    /// Queues `update` for every object that `descriptor` covers, with the object's components
    /// for writing.
    ///
    /// It is called for the objects that exist when the queue is applied. `update` runs while
    /// their object type is locked for writing, so entering a session in it panics.
    ///
    /// `guard` is the caller's; see [`remove_later`](Self::remove_later) for what it is for.
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container, or if its list names a component type
    /// twice.
    #[track_caller]
    pub fn bulk_update_later<L, F>(
        &self,
        guard: &TaskGuard,
        descriptor: &ViewDescriptor<L>,
        update: F,
    ) where
        L: ComponentList,
        F: for<'m> FnMut(ObjectIndex, L::Muts<'m>) + Send + 'static,
    {
        if let Some(operation) = self.bulk_update(descriptor, update) {
            guard.buffer(&self.shared.pending, operation);
        }
    }

    /// The queued operation that calls `update` for every object that `descriptor` covers, or
    /// `None` if no object type has the components of the list.
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container, or if its list names a component type
    /// twice.
    #[track_caller]
    pub(crate) fn bulk_update<L, F>(
        &self,
        descriptor: &ViewDescriptor<L>,
        update: F,
    ) -> Option<BulkUpdate<L, F>>
    where
        L: ComponentList,
        F: for<'m> FnMut(ObjectIndex, L::Muts<'m>) + Send + 'static,
    {
        self.assert_created(descriptor);

        // Without an object type there is no object to call `update` for.
        (!descriptor.parts.is_empty()).then(|| BulkUpdate::new(&descriptor.parts, update))
    }

    /// Gives the objects that `descriptor` covers to `run`, with their components for
    /// writing, so that the caller can split them and update the chunks on several threads.
    ///
    /// `run` is called once for each object type that has such objects, with those objects
    /// as one [`ChunkMut`]. It can update them itself with
    /// [`for_each`](ChunkMut::for_each), or split them with [`chunks`](ChunkMut::chunks) and
    /// send each chunk to another thread; [`len`](ChunkMut::len) says whether that is worth
    /// it. The objects of a chunk that `for_each` is not called on are left as they are.
    /// The container starts no thread itself.
    ///
    /// The update happens during the call and is not queued, and what is queued is not
    /// applied first. Like [`add_blocking`](Self::add_blocking), it waits until no session reads an
    /// object type, and takes `guard` by `&mut` so that the guard can't have one. The object
    /// types are locked for writing one after the other, each for its call of `run`.
    ///
    /// Entering a session panics in `run` on the calling thread, and in the closure of
    /// `for_each` on any thread. Elsewhere on another thread, a session that reads the object
    /// type waits until `run` returns, so `run` must not wait for that thread.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Health(pub u32);
    /// # #[nalfecs::object]
    /// # pub struct Monster { health: Health }
    /// # let container = Container::builder().with_container_of::<Monster>().build();
    /// # let mut guard = TaskGuard::new();
    /// # let monsters = (0..100).map(|health| Monster { health: Health(health) });
    /// # container.add_many_blocking(&mut guard, monsters, |_index| {})?;
    /// let descriptor = container.view_descriptor(component_types!(Health));
    ///
    /// container.bulk_update_split_blocking(&mut guard, &descriptor, |monsters| {
    ///     std::thread::scope(|scope| {
    ///         for chunk in monsters.chunks(4) {
    ///             scope.spawn(move || {
    ///                 chunk.for_each(|_index, components!(mut health)| health.0 += 1);
    ///             });
    ///         }
    ///     });
    /// });
    /// # Ok::<(), nalfecs::ObjectTypeNotStored>(())
    /// ```
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container, if its list names a component type
    /// twice, or if the current thread is applying queued operations; use
    /// [`bulk_update_later`](Self::bulk_update_later) there.
    #[track_caller]
    pub fn bulk_update_split_blocking<L: ComponentList>(
        &self,
        _guard: &mut TaskGuard,
        descriptor: &ViewDescriptor<L>,
        mut run: impl for<'c> FnMut(ChunkMut<'c, L>),
    ) {
        apply_scope::assert_not_applying(
            "`bulk_update_split_blocking` can't be called",
            "use `bulk_update_later` there",
        );
        self.assert_created(descriptor);
        for part in descriptor.parts.iter() {
            bulk_update::assert_no_component_type_twice(&part.component_container_ids);
        }

        // `run` is called below with an object type locked for writing. The mark makes what
        // would wait for that lock forever panic instead, as it does in a queued operation.
        let _scope = ApplyScope::enter();

        for part in descriptor.parts.iter() {
            let Some(object_container) = self
                .shared
                .object_containers
                .get(part.object_container_index.position())
            else {
                continue;
            };
            let mut objects = object_container.objects().write();

            {
                let (indices, mut all_component_containers) = objects.split_mut();
                // No two ids are the same, so each component container is taken once.
                let mut component_containers = part.component_container_ids.iter().map(|id| {
                    all_component_containers
                        .get_mut(usize::from(*id))
                        .and_then(Option::take)
                });

                if let Some(slices) = L::slices_mut(&mut component_containers)
                    && !indices.is_empty()
                {
                    run(ChunkMut::new(
                        part.object_container_index,
                        indices,
                        slices,
                        self.shared.clock.next(),
                    ));
                }
            }

            // The threads that waited meanwhile come before any thread that arrives later.
            parking_lot::RwLockWriteGuard::unlock_fair(objects);
        }
    }

    /// Applies what `guard` has queued, and the operations that reached the queue before the
    /// call, in the order they reached it. It waits for locks if it has to.
    ///
    /// What another guard has queued and not handed over yet is not among them: see
    /// [`TaskGuard`] for when a guard hands over.
    ///
    /// It takes `guard` by `&mut`, so that the guard can't have a session: it would wait
    /// forever for a session that reads what it changes.
    ///
    /// # Panics
    ///
    /// If the current thread is applying queued operations already.
    #[track_caller]
    pub fn apply_pending_blocking(&self, guard: &mut TaskGuard) {
        self.shared.pending.apply(
            guard.queued_for(&self.shared.pending),
            &self.shared.object_containers,
            &self.shared.clock,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::hash::{BuildHasher, BuildHasherDefault, Hasher};

    use super::*;

    #[test]
    fn the_hash_of_a_type_id_is_what_it_writes() {
        let hashes = BuildHasherDefault::<TypeIdHasher>::default();

        let hash = hashes.hash_one(TypeId::of::<u8>());

        assert_eq!(hash, hashes.hash_one(TypeId::of::<u8>()));
        assert_ne!(hash, hashes.hash_one(TypeId::of::<u16>()));
    }

    #[test]
    fn a_key_written_as_bytes_is_hashed_too() {
        let hash_of = |bytes: &[u8]| {
            let mut hasher = TypeIdHasher::default();
            hasher.write(bytes);
            hasher.finish()
        };

        assert_eq!(hash_of(&[1, 2, 3]), hash_of(&[1, 2, 3]));
        assert_ne!(hash_of(&[1, 2, 3]), hash_of(&[3, 2, 1]));
        assert_ne!(hash_of(&[1, 2, 3]), hash_of(&[1, 2]));
    }
}
