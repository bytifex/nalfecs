use std::{iter::Sum, marker::PhantomData};

use crate::{
    AnyObject, ComponentList, ObjectIndex, ObjectIndexInObjectContainer,
    chunks::{Chunk, Chunks},
    component_ref::ComponentSource,
    session::SessionCore,
    view_descriptor::ViewDescriptorPart,
    view_descriptors::{LockedObjectContainer, LockedPart, LockedParts},
};

/// Read access to the components of the list `L`, for every object that has all of them.
///
/// A view comes from a [`Session`](crate::Session), which keeps the components locked for
/// reading until it ends.
///
/// A view is a few references into its session, so it is cheap to take and to copy.
///
/// `T` is the type of the objects, if the view is on one object type only
/// ([`ViewDescriptor::on`](crate::ViewDescriptor::on)): the view then hands out the index of
/// each object as an `ObjectIndex<T>`. Any other view hands out [`ObjectIndex`]es without an
/// object type.
///
/// A view can be sent to another thread, and held across an `.await`; see
/// [`TaskGuard`](crate::TaskGuard) for what to keep in mind then.
pub struct View<'a, L, T = AnyObject> {
    session: &'a SessionCore<'a>,
    /// What the view's descriptor knows about each object container it covers.
    descriptor_parts: &'a [ViewDescriptorPart],
    /// What the session recorded for each of them, in the same order.
    parts: &'a [LockedPart],
    _component_list: PhantomData<fn() -> L>,
    _object_type: PhantomData<fn() -> T>,
}

impl<L, T> Clone for View<'_, L, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L, T> Copy for View<'_, L, T> {}

/// What a lock taker does when a lock is held by a writer.
#[derive(Clone, Copy)]
pub(crate) enum WhenLocked {
    Wait,
    GiveUp,
}

impl<'a, L: ComponentList, T> View<'a, L, T> {
    /// A view of `descriptor_parts`, which are parts of a view descriptor for the list `L`.
    /// The session that `locked` comes from has locked their object containers, and `locked`
    /// has what it recorded for them at its front.
    #[inline]
    pub(crate) fn new(
        descriptor_parts: &'a [ViewDescriptorPart],
        locked: &mut LockedParts<'a>,
    ) -> Self {
        let (parts, rest) = locked
            .parts
            .split_at_checked(descriptor_parts.len())
            .expect("a session records every part of its descriptors");
        locked.parts = rest;

        Self {
            session: locked.session,
            descriptor_parts,
            parts,
            _component_list: PhantomData,
            _object_type: PhantomData,
        }
    }

    /// The object containers of the view, which its session has locked.
    fn object_containers(&self) -> impl Iterator<Item = &'a LockedObjectContainer<'a>> {
        let locked = &self.session.locked;

        self.parts.iter().map(|part| locked.object_container(part))
    }

    /// The number of objects in the view.
    pub fn len(&self) -> usize {
        self.object_containers()
            .map(|object_container| object_container.objects.object_indices().len())
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.object_containers()
            .all(|object_container| object_container.objects.object_indices().is_empty())
    }

    /// The components of the object, or `None` if the object doesn't exist or lacks a component
    /// of the list.
    pub fn get(&self, index: impl Into<ObjectIndex>) -> Option<L::Refs<'_>> {
        let index = index.into();
        let (descriptor_part, part) =
            self.descriptor_parts
                .iter()
                .zip(self.parts)
                .find(|(descriptor_part, _part)| {
                    descriptor_part.object_container_index == index.object_container_index
                })?;

        // Looked up first: an object that doesn't exist needs no look at the components.
        let position = self
            .session
            .locked
            .object_container(part)
            .objects
            .object_indices()
            .position_of(index.object_index_in_object_container)?;

        ViewObjectType::<L, T>::new(self.session, descriptor_part, part).at(position)
    }

    /// Iterates over the object types of the view, with the objects of each type.
    ///
    /// [`for_each`](Self::for_each) and the other methods that visit the objects are loops
    /// over it. It is for what a closure can't do, such as a loop with `break`.
    ///
    /// Every call, and so every one of those methods, finds again where each object type
    /// stores the components, which costs a few nanoseconds per component and object type.
    /// To go over the same objects several times, keep the object types it yields, which are
    /// `Copy`, and loop over those.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # container.add_blocking(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter_blocking(&mut guard, &descriptor);
    /// let view = session.views();
    /// let mut sum = 0.0;
    /// for object_type in view.object_types() {
    ///     for (_index, components!(position, velocity)) in object_type.iter() {
    ///         sum += position.0 * velocity.0;
    ///     }
    /// }
    /// # assert_eq!(sum, 2.0);
    /// ```
    pub fn object_types(&self) -> ViewObjectTypes<'_, L, T> {
        ViewObjectTypes {
            session: self.session,
            parts: self.descriptor_parts.iter().zip(self.parts),
            _component_list: PhantomData,
            _object_type: PhantomData,
        }
    }

    /// Calls `f` for each object of the view, with the object's index and components.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # container.add_blocking(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter_blocking(&mut guard, &descriptor);
    /// let view = session.views();
    /// view.for_each(|_index, components!(position, velocity)| {
    ///     let moved = position.0 + velocity.0;
    ///     position.update_later(move |position| position.0 = moved);
    /// });
    /// ```
    pub fn for_each<'v>(&'v self, mut f: impl FnMut(ObjectIndex<T>, L::Refs<'v>)) {
        for object_type in self.object_types() {
            for (index, components) in object_type.iter() {
                f(index, components);
            }
        }
    }

    /// Calls `f` for each object of the view, with what it returned for the object before
    /// and the object's index and components. `f` gets `init` for the first object.
    ///
    /// Returns what `f` returned for the last object, or `init` if the view has no objects.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # container.add_blocking(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter_blocking(&mut guard, &descriptor);
    /// let view = session.views();
    /// let fastest = view.fold(0.0, |fastest: f32, _index, components!(_position, velocity)| {
    ///     fastest.max(velocity.0)
    /// });
    /// # assert_eq!(fastest, 2.0);
    /// ```
    pub fn fold<'v, B>(
        &'v self,
        init: B,
        mut f: impl FnMut(B, ObjectIndex<T>, L::Refs<'v>) -> B,
    ) -> B {
        let mut accumulator = init;
        for object_type in self.object_types() {
            for (index, components) in object_type.iter() {
                accumulator = f(accumulator, index, components);
            }
        }

        accumulator
    }

    /// The sum of what `f` returns for the objects of the view.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # container.add_blocking(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter_blocking(&mut guard, &descriptor);
    /// let view = session.views();
    /// let sum: f32 = view.sum(|_index, components!(position, velocity)| position.0 * velocity.0);
    /// # assert_eq!(sum, 2.0);
    /// ```
    pub fn sum<'v, S, V>(&'v self, mut f: impl FnMut(ObjectIndex<T>, L::Refs<'v>) -> V) -> S
    where
        S: Sum<V>,
    {
        self.object_types()
            .flat_map(|object_type| object_type.iter())
            .map(|(index, components)| f(index, components))
            .sum()
    }

    /// The number of objects of the view that `predicate` returns `true` for.
    ///
    /// [`len`](Self::len) is the number of all objects.
    pub fn count<'v>(
        &'v self,
        mut predicate: impl FnMut(ObjectIndex<T>, L::Refs<'v>) -> bool,
    ) -> usize {
        self.fold(0, |count, index, components| {
            count + usize::from(predicate(index, components))
        })
    }

    /// The first object of the view that `predicate` returns `true` for, with its components.
    ///
    /// The objects after it are not visited.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # container.add_blocking(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter_blocking(&mut guard, &descriptor);
    /// let view = session.views();
    /// let moving = view.find(|_index, components!(_position, velocity)| velocity.0 != 0.0);
    /// # assert!(moving.is_some());
    /// if let Some((_index, components!(position, _velocity))) = moving {
    ///     println!("the first moving object is at {}", position.0);
    /// }
    /// ```
    pub fn find<'v>(
        &'v self,
        mut predicate: impl FnMut(ObjectIndex<T>, L::Refs<'v>) -> bool,
    ) -> Option<(ObjectIndex<T>, L::Refs<'v>)> {
        for object_type in self.object_types() {
            for (index, components) in object_type.iter() {
                if predicate(index, components) {
                    return Some((index, components));
                }
            }
        }

        None
    }

    /// Whether `predicate` returns `true` for an object of the view.
    ///
    /// The objects after the first such object are not visited.
    pub fn any<'v>(
        &'v self,
        mut predicate: impl FnMut(ObjectIndex<T>, L::Refs<'v>) -> bool,
    ) -> bool {
        for object_type in self.object_types() {
            for (index, components) in object_type.iter() {
                if predicate(index, components) {
                    return true;
                }
            }
        }

        false
    }

    /// Whether `predicate` returns `true` for every object of the view.
    ///
    /// The objects after the first one that it returns `false` for are not visited.
    pub fn all<'v>(
        &'v self,
        mut predicate: impl FnMut(ObjectIndex<T>, L::Refs<'v>) -> bool,
    ) -> bool {
        for object_type in self.object_types() {
            for (index, components) in object_type.iter() {
                if !predicate(index, components) {
                    return false;
                }
            }
        }

        true
    }
}

/// The objects of one object type in a [`View`], with their components of the list `L`.
pub struct ViewObjectType<'v, L: ComponentList, T = AnyObject> {
    source: ComponentSource<'v>,
    /// The object container of the object type, which the view's session has locked.
    object_container: &'v LockedObjectContainer<'v>,
    /// The index of the object at each position, looked up once for all objects.
    indices: &'v [ObjectIndexInObjectContainer],
    /// Each component of the list as a slice. The components of the object at a position are
    /// at that position of every slice.
    slices: L::Slices<'v>,
    _object_type: PhantomData<fn() -> T>,
}

impl<'v, L: ComponentList, T> ViewObjectType<'v, L, T> {
    /// The object type that `descriptor_part` is about, for which `session` recorded `part`.
    ///
    /// # Panics
    ///
    /// If `descriptor_part` is not a part of a view descriptor for the list `L`.
    fn new(
        session: &'v SessionCore<'v>,
        descriptor_part: &'v ViewDescriptorPart,
        part: &'v LockedPart,
    ) -> Self {
        let object_container = session.locked.object_container(part);
        let objects = &*object_container.objects;
        let mut component_containers = descriptor_part
            .component_container_ids
            .iter()
            .map(|id| (*id, objects.component_container(*id)));

        Self {
            source: ComponentSource { session, part },
            object_container,
            indices: objects.indices_by_position(),
            slices: L::slices(&mut component_containers)
                .expect("a view's part stores the components of its component list"),
            _object_type: PhantomData,
        }
    }

    /// The number of objects.
    pub fn len(&self) -> usize {
        self.indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// The components of the object, or `None` if the object is not of this object type or
    /// doesn't exist.
    ///
    /// It looks up only the object: where the object type stores its components is known
    /// already, which makes it fast for many lookups of objects of one object type.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # let bullets = [container.add_blocking(&mut guard, Bullet { position: Position(1.0) }).unwrap()];
    /// # let descriptor = container.view_descriptor(component_types!(Position));
    /// # let session = container.enter_blocking(&mut guard, &descriptor);
    /// let view = session.views();
    /// let mut sum = 0.0;
    /// for object_type in view.object_types() {
    ///     for bullet in &bullets {
    ///         if let Some(components!(position)) = object_type.get(*bullet) {
    ///             sum += position.0;
    ///         }
    ///     }
    /// }
    /// # assert_eq!(sum, 1.0);
    /// ```
    pub fn get(&self, index: impl Into<ObjectIndex>) -> Option<L::Refs<'v>> {
        let index = index.into();
        if index.object_container_index != self.object_container.index {
            return None;
        }
        let position = self
            .object_container
            .objects
            .object_indices()
            .position_of(index.object_index_in_object_container)?;

        self.at(position)
    }

    /// The components of the object at `position`, or `None` if there are fewer objects.
    fn at(&self, position: usize) -> Option<L::Refs<'v>> {
        L::refs(self.slices, position, self.source)
    }

    /// Iterates over the objects, with their components.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # container.add_blocking(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter_blocking(&mut guard, &descriptor);
    /// let view = session.views();
    /// for object_type in view.object_types() {
    ///     for (_index, components!(position, velocity)) in object_type.iter() {
    ///         let moved = position.0 + velocity.0;
    ///         position.update_later(move |position| position.0 = moved);
    ///     }
    /// }
    /// ```
    pub fn iter(&self) -> ViewObjectTypeIter<'v, L, T> {
        let object_type = self.cut();

        ViewObjectTypeIter {
            object_type,
            objects: L::iter(object_type.slices, object_type.indices),
        }
    }

    /// The same object type, with every slice cut to the number of objects.
    ///
    /// The slices are that long already, but the compiler can't know. Cut here, where a loop
    /// starts, they all have one length that it sees, and it drops the test for every object
    /// that a tracked component has a tick: a loop that counts by
    /// [`change`](crate::ComponentRef::change) takes half the time (rustc 1.100.1). A cut
    /// where the object type is built doesn't do that: the lengths are lost when that
    /// function is not inlined.
    #[inline]
    fn cut(&self) -> Self {
        Self {
            slices: L::cut(self.slices, self.indices.len())
                .expect("an object type has every component of each of its objects"),
            ..*self
        }
    }

    /// Iterates over the objects at the positions from `start` up to `end`, with their
    /// components. Positions that no object is at are left out.
    pub(crate) fn iter_range(&self, start: usize, end: usize) -> ViewObjectTypeIter<'v, L, T> {
        let object_type = self.cut();

        ViewObjectTypeIter {
            object_type,
            objects: L::iter_range(object_type.slices, object_type.indices, start, end),
        }
    }

    /// Splits the objects into at most `chunks` chunks of about the same size, and into one
    /// if `chunks` is 0. No chunk is empty, so fewer objects than `chunks` give a chunk each.
    ///
    /// Each chunk can go to another thread, which reads its objects while the session lasts. To
    /// write the components of every object on several threads, see
    /// [`Container::bulk_update_split_blocking`](crate::Container::bulk_update_split_blocking):
    /// updates that are queued through a chunk all go through the session's one guard.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Health(pub u64);
    /// # #[nalfecs::object]
    /// # pub struct Monster { health: Health }
    /// # let container = Container::builder().with_container_of::<Monster>().build();
    /// # let mut guard = TaskGuard::new();
    /// # let monsters = (0..100).map(|health| Monster { health: Health(health) });
    /// # container.add_many_blocking(&mut guard, monsters, |_index| {})?;
    /// # let descriptor = container.view_descriptor(component_types!(Health));
    /// # let session = container.enter_blocking(&mut guard, &descriptor);
    /// let view = session.views();
    /// let total: u64 = std::thread::scope(|scope| {
    ///     let workers: Vec<_> = view
    ///         .object_types()
    ///         .flat_map(|object_type| object_type.chunks(4))
    ///         .map(|chunk| {
    ///             scope.spawn(move || {
    ///                 chunk
    ///                     .iter()
    ///                     .map(|(_index, components!(health))| health.0)
    ///                     .sum::<u64>()
    ///             })
    ///         })
    ///         .collect();
    ///
    ///     workers
    ///         .into_iter()
    ///         .map(|worker| worker.join().expect("no worker panics"))
    ///         .sum()
    /// });
    /// assert_eq!(total, 4950);
    /// # Ok::<(), nalfecs::ObjectTypeNotStored>(())
    /// ```
    pub fn chunks(&self, chunks: usize) -> Chunks<'v, L, T> {
        Chunk::new(*self, 0, self.len()).chunks(chunks)
    }
}

impl<L: ComponentList, T> Clone for ViewObjectType<'_, L, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: ComponentList, T> Copy for ViewObjectType<'_, L, T> {}

/// An iterator over the object types of a [`View`]: see [`View::object_types`].
pub struct ViewObjectTypes<'v, L, T = AnyObject> {
    session: &'v SessionCore<'v>,
    /// What the view's descriptor knows and what the session recorded, for each object type
    /// that is left.
    parts:
        std::iter::Zip<std::slice::Iter<'v, ViewDescriptorPart>, std::slice::Iter<'v, LockedPart>>,
    _component_list: PhantomData<fn() -> L>,
    _object_type: PhantomData<fn() -> T>,
}

impl<'v, L: ComponentList, T> Iterator for ViewObjectTypes<'v, L, T> {
    type Item = ViewObjectType<'v, L, T>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (descriptor_part, part) = self.parts.next()?;

        Some(ViewObjectType::new(self.session, descriptor_part, part))
    }
}

/// An iterator over the objects of one object type in a [`View`], with their components: see
/// [`ViewObjectType::iter`].
pub struct ViewObjectTypeIter<'v, L: ComponentList, T = AnyObject> {
    object_type: ViewObjectType<'v, L, T>,
    /// The index and the components of each object that is left.
    ///
    /// Zipped slice iterators and not positions: `zip` tests once per object whether one is
    /// left, where reading every slice at a position tests once per slice, and a loop with
    /// several end tests is not vectorised (rustc 1.100.1).
    objects: L::Iter<'v>,
}

impl<'v, L: ComponentList, T> Iterator for ViewObjectTypeIter<'v, L, T> {
    type Item = (ObjectIndex<T>, L::Refs<'v>);

    // Always inlined: a `next` that is not inlined costs a call per object that returns the
    // components through memory. The compiler's estimate of its cost grows with the list (70
    // with 3 components, 195 with 8), and the limit is 325 where a list is iterated in several
    // loops (rustc 1.100.1).
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        let components = self.objects.next()?;
        let (_position, index, components) =
            L::refs_of(components, self.object_type.slices, self.object_type.source);

        Some((
            ObjectIndex::new(self.object_type.object_container.index, *index),
            components,
        ))
    }
}
