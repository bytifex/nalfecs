use std::{iter::Sum, marker::PhantomData};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentList, ObjectIndex, ObjectIndexInObjectContainer, component_ref::ComponentSource,
    view_descriptor::ViewDescriptorPart, view_descriptors::LockedParts,
};

/// Read access to the components of the list `L`, for every object that has all of them.
///
/// A view comes from a [`Session`](crate::Session), which keeps the components locked for
/// reading until it ends.
///
/// A view can be sent to another thread, and held across an `.await`; see
/// [`TaskGuard`](crate::TaskGuard) for what to keep in mind then.
pub struct View<'a, L> {
    parts: SboVec<ViewPart<'a>, 8>,
    _component_list: PhantomData<fn() -> L>,
}

/// What a lock taker does when a lock is held by a writer.
#[derive(Clone, Copy)]
pub(crate) enum WhenLocked {
    Wait,
    GiveUp,
}

impl<'a, L: ComponentList> View<'a, L> {
    /// A view of `parts`, which are parts of a view descriptor for the list `L`, in the order
    /// of their object containers. The session that `locked` comes from has locked them.
    #[inline]
    pub(crate) fn new(
        parts: impl Iterator<Item = &'a ViewDescriptorPart>,
        locked: &mut LockedParts<'a, '_>,
    ) -> Self {
        // Both are in the order of the object containers.
        let mut object_containers = locked.object_containers.iter();
        let parts = parts
            .map(|descriptor| {
                let object_container = object_containers
                    .find(|locked| locked.index == descriptor.object_container_index)
                    .expect("a session locks the object containers of its descriptors");

                ViewPart {
                    descriptor,
                    source: ComponentSource {
                        object_container_index: descriptor.object_container_index,
                        objects: &*object_container.objects,
                        pending: &locked.container.pending,
                        guard: locked.guard,
                        last_visit: *locked
                            .last_visits
                            .next()
                            .expect("a session records the last visit of each part"),
                    },
                }
            })
            .collect();

        Self {
            parts,
            _component_list: PhantomData,
        }
    }

    /// The number of objects in the view.
    pub fn len(&self) -> usize {
        self.parts
            .iter()
            .map(|part| part.source.objects.object_indices().len())
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.parts
            .iter()
            .all(|part| part.source.objects.object_indices().is_empty())
    }

    /// The components of the object, or `None` if the object doesn't exist or lacks a component
    /// of the list.
    pub fn get(&self, index: ObjectIndex) -> Option<L::Refs<'_>> {
        let part = self
            .parts
            .iter()
            .find(|part| part.source.object_container_index == index.object_container_index)?;
        let position = part
            .source
            .objects
            .object_indices()
            .position_of(index.object_index_in_object_container)?;

        part.components::<L>().at(position)
    }

    /// Iterates over the object types of the view, with the objects of each type.
    ///
    /// [`for_each`](Self::for_each) and the other methods that visit the objects are loops
    /// over it. It is for what a closure can't do, such as a loop with `break`.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # container.try_add(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter(&mut guard, &descriptor);
    /// let view = session.views();
    /// let mut sum = 0.0;
    /// for object_type in view.object_types() {
    ///     for (_index, components!(position, velocity)) in object_type.iter() {
    ///         sum += position.0 * velocity.0;
    ///     }
    /// }
    /// # assert_eq!(sum, 2.0);
    /// ```
    pub fn object_types(&self) -> ViewObjectTypes<'_, L> {
        ViewObjectTypes {
            parts: self.parts.iter(),
            _component_list: PhantomData,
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
    /// # container.try_add(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter(&mut guard, &descriptor);
    /// let view = session.views();
    /// view.for_each(|_index, components!(position, velocity)| {
    ///     let moved = position.0 + velocity.0;
    ///     position.update_later(move |position| position.0 = moved);
    /// });
    /// ```
    pub fn for_each<'v>(&'v self, mut f: impl FnMut(ObjectIndex, L::Refs<'v>)) {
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
    /// # container.try_add(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter(&mut guard, &descriptor);
    /// let view = session.views();
    /// let fastest = view.fold(0.0, |fastest: f32, _index, components!(_position, velocity)| {
    ///     fastest.max(velocity.0)
    /// });
    /// # assert_eq!(fastest, 2.0);
    /// ```
    pub fn fold<'v, B>(
        &'v self,
        init: B,
        mut f: impl FnMut(B, ObjectIndex, L::Refs<'v>) -> B,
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
    /// # container.try_add(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter(&mut guard, &descriptor);
    /// let view = session.views();
    /// let sum: f32 = view.sum(|_index, components!(position, velocity)| position.0 * velocity.0);
    /// # assert_eq!(sum, 2.0);
    /// ```
    pub fn sum<'v, S, T>(&'v self, mut f: impl FnMut(ObjectIndex, L::Refs<'v>) -> T) -> S
    where
        S: Sum<T>,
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
        mut predicate: impl FnMut(ObjectIndex, L::Refs<'v>) -> bool,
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
    /// # container.try_add(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter(&mut guard, &descriptor);
    /// let view = session.views();
    /// let moving = view.find(|_index, components!(_position, velocity)| velocity.0 != 0.0);
    /// # assert!(moving.is_some());
    /// if let Some((_index, components!(position, _velocity))) = moving {
    ///     println!("the first moving object is at {}", position.0);
    /// }
    /// ```
    pub fn find<'v>(
        &'v self,
        mut predicate: impl FnMut(ObjectIndex, L::Refs<'v>) -> bool,
    ) -> Option<(ObjectIndex, L::Refs<'v>)> {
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
    pub fn any<'v>(&'v self, mut predicate: impl FnMut(ObjectIndex, L::Refs<'v>) -> bool) -> bool {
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
    pub fn all<'v>(&'v self, mut predicate: impl FnMut(ObjectIndex, L::Refs<'v>) -> bool) -> bool {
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

/// One object container of a view, which the view's session has locked for reading.
struct ViewPart<'a> {
    descriptor: &'a ViewDescriptorPart,
    source: ComponentSource<'a>,
}

impl ViewPart<'_> {
    /// # Panics
    ///
    /// If the part was not locked for the component list `L`.
    fn components<L: ComponentList>(&self) -> ViewObjectType<'_, L> {
        let mut component_containers = self
            .descriptor
            .component_container_ids
            .iter()
            .map(|id| (*id, self.source.objects.component_container(*id)));

        ViewObjectType {
            source: &self.source,
            indices: self.source.objects.indices_by_position(),
            slices: L::slices(&mut component_containers)
                .expect("a view's part stores the components of its component list"),
        }
    }
}

/// The objects of one object type in a [`View`], with their components of the list `L`.
pub struct ViewObjectType<'v, L: ComponentList> {
    source: &'v ComponentSource<'v>,
    /// The index of the object at each position, looked up in `source` once for all objects.
    indices: &'v [ObjectIndexInObjectContainer],
    /// Each component of the list as a slice. The components of the object at a position are
    /// at that position of every slice.
    slices: L::Slices<'v>,
}

impl<'v, L: ComponentList> ViewObjectType<'v, L> {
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
    /// For many lookups of objects of one object type, this is faster than [`View::get`],
    /// which finds where the object type stores its components on every call.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types, components};
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # let mut guard = TaskGuard::new();
    /// # let bullets = [container.try_add(&mut guard, Bullet { position: Position(1.0) }).unwrap()];
    /// # let descriptor = container.view_descriptor(component_types!(Position));
    /// # let session = container.enter(&mut guard, &descriptor);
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
    pub fn get(&self, index: ObjectIndex) -> Option<L::Refs<'v>> {
        if index.object_container_index != self.source.object_container_index {
            return None;
        }
        let position = self
            .source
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
    /// # container.try_add(&mut guard, Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// # let session = container.enter(&mut guard, &descriptor);
    /// let view = session.views();
    /// for object_type in view.object_types() {
    ///     for (_index, components!(position, velocity)) in object_type.iter() {
    ///         let moved = position.0 + velocity.0;
    ///         position.update_later(move |position| position.0 = moved);
    ///     }
    /// }
    /// ```
    pub fn iter(&self) -> ViewObjectTypeIter<'v, L> {
        ViewObjectTypeIter {
            object_type: *self,
            objects: L::iter(self.slices, self.indices),
        }
    }
}

impl<L: ComponentList> Clone for ViewObjectType<'_, L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: ComponentList> Copy for ViewObjectType<'_, L> {}

/// An iterator over the object types of a [`View`]: see [`View::object_types`].
pub struct ViewObjectTypes<'v, L> {
    parts: std::slice::Iter<'v, ViewPart<'v>>,
    _component_list: PhantomData<fn() -> L>,
}

impl<'v, L: ComponentList> Iterator for ViewObjectTypes<'v, L> {
    type Item = ViewObjectType<'v, L>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.parts.next().map(ViewPart::components)
    }
}

/// An iterator over the objects of one object type in a [`View`], with their components: see
/// [`ViewObjectType::iter`].
pub struct ViewObjectTypeIter<'v, L: ComponentList> {
    object_type: ViewObjectType<'v, L>,
    /// The index and the components of each object that is left.
    ///
    /// Zipped slice iterators and not positions: `zip` tests once per object whether one is
    /// left, where reading every slice at a position tests once per slice, and a loop with
    /// several end tests is not vectorised (rustc 1.100.1).
    objects: L::Iter<'v>,
}

impl<'v, L: ComponentList> Iterator for ViewObjectTypeIter<'v, L> {
    type Item = (ObjectIndex, L::Refs<'v>);

    // Always inlined: a `next` that is not inlined costs a call per object that returns the
    // components through memory. The compiler's estimate of its cost grows with the list (70
    // with 3 components, 195 with 8), and the limit is 325 where a list is iterated in several
    // loops (rustc 1.100.1).
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        let components = self.objects.next()?;
        let source = self.object_type.source;
        let (_position, index, components) =
            L::refs_of(components, self.object_type.slices, source);

        Some((
            ObjectIndex::new(source.object_container_index, *index),
            components,
        ))
    }
}
