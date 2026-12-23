use std::{iter::Zip, marker::PhantomData};

use bytifex_utils::containers::sbo_vec::SboVec;
use parking_lot::{RecursiveRwLock, RecursiveRwLockReadGuard};

use crate::{
    ComponentList, ObjectIndex, ObjectIndexInObjectContainer, WouldBlock,
    component_ref::ComponentSource, container::ContainerShared, lock_scope::ViewScope,
    object_container::ObjectContainer, view_descriptor::ViewDescriptorPart,
};

/// Read access to the components of the list `L`, for every object that has all of them.
///
/// The components are locked for reading while the view exists.
pub struct View<'a, L> {
    // The fields are dropped in this order: the locks are released, then the view is no longer
    // counted for its thread, and then queued operations are applied.
    parts: SboVec<ViewPart<'a>, 8>,
    _scope: ViewScope,
    _try_apply_pending: TryApplyPendingOnDrop<'a>,
    _component_list: PhantomData<fn() -> L>,
}

/// Applies queued operations when it is dropped, as far as that needs no waiting.
struct TryApplyPendingOnDrop<'a> {
    container: &'a ContainerShared,
}

impl Drop for TryApplyPendingOnDrop<'_> {
    fn drop(&mut self) {
        // An operation that panics during a panic would abort the program.
        if !std::thread::panicking() {
            self.container
                .pending
                .try_apply(&self.container.object_containers, &self.container.clock);
        }
    }
}

/// What a lock taker does when a lock is held by a writer.
#[derive(Clone, Copy)]
pub(crate) enum WhenLocked {
    Wait,
    GiveUp,
}

impl<'a, L: ComponentList> View<'a, L> {
    /// Locks the object containers of `parts`, which are parts of a view descriptor for the
    /// list `L` that was created for `container`.
    ///
    /// If the current thread holds no view yet, it passes the container's gate first. Before
    /// that, and when the view is dropped, it applies the container's queued operations as far
    /// as that needs no waiting.
    ///
    /// Fails only with [`WhenLocked::GiveUp`].
    ///
    /// # Panics
    ///
    /// If `parts` were not created for `container`, or if the current thread is applying
    /// queued operations.
    #[track_caller]
    pub(crate) fn lock(
        container: &'a ContainerShared,
        parts: impl Iterator<Item = &'a ViewDescriptorPart>,
        when_locked: WhenLocked,
    ) -> Result<Self, WouldBlock> {
        container
            .pending
            .try_apply(&container.object_containers, &container.clock);

        // Entered before any lock is taken, so that it panics instead of waiting.
        let scope = ViewScope::enter();
        if scope.is_outermost() {
            container.gate.pass(when_locked)?;
        }

        let parts = parts
            .map(|part_descriptor| {
                let object_container = container
                    .object_containers
                    .get(part_descriptor.object_container_index.position())
                    .expect("the object container of a view descriptor's part exists");

                ViewPart::lock(
                    object_container.as_ref(),
                    part_descriptor,
                    container,
                    when_locked,
                )
            })
            .collect::<Result<_, _>>()?;

        Ok(Self {
            parts,
            _scope: scope,
            _try_apply_pending: TryApplyPendingOnDrop { container },
            _component_list: PhantomData,
        })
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

        let (_index, components) = part.components::<L>().get(position)?;
        Some(components)
    }

    /// Iterates over the object types of the view, with the components of each type's objects
    /// as slices.
    ///
    /// ```
    /// # use nalfecs::{Container, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # container.try_add(Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// let view = container.view(&descriptor);
    /// let mut sum = 0.0;
    /// for slices in view.slices() {
    ///     let components!(positions, velocities) = slices.components();
    ///     for (position, velocity) in positions.iter().zip(velocities.iter()) {
    ///         sum += position.0 * velocity.0;
    ///     }
    /// }
    /// # assert_eq!(sum, 2.0);
    /// ```
    pub fn slices(&self) -> ViewSlices<'_, L> {
        ViewSlices {
            parts: self.parts.iter(),
            _component_list: PhantomData,
        }
    }

    /// Iterates over the objects of the view, with their components.
    ///
    /// The iterator's methods that visit every object without stopping early (`for_each`,
    /// `fold`, `sum`, `count`) are faster than a `for` loop over it: they run one loop per
    /// object type, as a loop over [`slices`](Self::slices) does.
    pub fn iter(&self) -> ViewIter<'_, L> {
        ViewIter {
            slices: self.slices(),
            current_part: None,
        }
    }
}

impl<'v, L: ComponentList> IntoIterator for &'v View<'_, L> {
    type Item = (ObjectIndex, L::Refs<'v>);
    type IntoIter = ViewIter<'v, L>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// One object container of a view, locked for reading.
struct ViewPart<'a> {
    descriptor: &'a ViewDescriptorPart,
    source: ComponentSource<'a>,
}

impl<'a> ViewPart<'a> {
    fn lock(
        object_container: &'a dyn ObjectContainer,
        descriptor: &'a ViewDescriptorPart,
        container: &'a ContainerShared,
        when_locked: WhenLocked,
    ) -> Result<Self, WouldBlock> {
        let objects = read(object_container.objects(), when_locked)?;
        // Read with the lock held, so that it covers every change made before the lock.
        let last_visit = descriptor.visit(container.clock.latest());

        Ok(Self {
            descriptor,
            source: ComponentSource {
                object_container_index: descriptor.object_container_index,
                objects,
                pending: &container.pending,
                last_visit,
            },
        })
    }

    /// # Panics
    ///
    /// If the part was not locked for the component list `L`.
    fn components<L: ComponentList>(&self) -> ComponentSlices<'_, L> {
        let mut component_containers = self.descriptor.component_locations.iter().map(|location| {
            let component_container = location
                .component_container_id()
                .and_then(|id| self.source.objects.component_container(id));

            (*location, component_container)
        });

        ComponentSlices {
            source: &self.source,
            indices: self.source.objects.indices_by_position(),
            slices: L::slices(&mut component_containers)
                .expect("a view's part stores the components of its component list"),
        }
    }
}

fn read<T: ?Sized>(
    lock: &RecursiveRwLock<T>,
    when_locked: WhenLocked,
) -> Result<RecursiveRwLockReadGuard<'_, T>, WouldBlock> {
    match when_locked {
        WhenLocked::Wait => Ok(lock.read()),
        WhenLocked::GiveUp => lock.try_read().ok_or(WouldBlock),
    }
}

/// The objects of one object type in a [`View`], with each component of the list `L` as a
/// slice.
///
/// The components of the object at a position are at that position of every slice.
pub struct ComponentSlices<'v, L: ComponentList> {
    source: &'v ComponentSource<'v>,
    /// The index of the object at each position, looked up in `source` once for all objects.
    indices: &'v [ObjectIndexInObjectContainer],
    slices: L::Slices<'v>,
}

impl<'v, L: ComponentList> ComponentSlices<'v, L> {
    /// The number of objects, which is the length of every slice.
    pub fn len(&self) -> usize {
        self.indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// The slices, nested like the list: [`components!`](crate::components) is the pattern
    /// for them.
    pub fn components(&self) -> L::Slices<'v> {
        self.slices
    }

    /// The index of the object at `position`, or `None` if there are fewer objects.
    #[inline]
    pub fn object_index(&self, position: usize) -> Option<ObjectIndex> {
        Some(ObjectIndex::new(
            self.source.object_container_index,
            *self.indices.get(position)?,
        ))
    }

    /// The object at `position` with its components, or `None` if there are fewer objects.
    #[inline]
    pub fn get(&self, position: usize) -> Option<(ObjectIndex, L::Refs<'v>)> {
        Some((
            self.object_index(position)?,
            L::refs(self.slices, position, self.source)?,
        ))
    }

    /// Iterates over the objects, with their components.
    ///
    /// Inside a loop over [`View::slices`], this is the fastest `for` loop over the objects of
    /// a view: [`View::iter`] yields the same objects in one loop, but slower.
    ///
    /// ```
    /// # use nalfecs::{Container, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # container.try_add(Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// let view = container.view(&descriptor);
    /// for slices in view.slices() {
    ///     for (_index, components!(position, velocity)) in slices.iter() {
    ///         let moved = position.0 + velocity.0;
    ///         position.update_later(move |position| position.0 = moved);
    ///     }
    /// }
    /// ```
    pub fn iter(&self) -> ComponentSlicesIter<'v, L> {
        ComponentSlicesIter {
            slices: *self,
            objects: self.indices.iter().zip(L::iter(self.slices, self.len())),
        }
    }
}

impl<L: ComponentList> Clone for ComponentSlices<'_, L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: ComponentList> Copy for ComponentSlices<'_, L> {}

/// An iterator over the object types of a [`View`]: see [`View::slices`].
pub struct ViewSlices<'v, L> {
    parts: std::slice::Iter<'v, ViewPart<'v>>,
    _component_list: PhantomData<fn() -> L>,
}

impl<'v, L: ComponentList> Iterator for ViewSlices<'v, L> {
    type Item = ComponentSlices<'v, L>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.parts.next().map(ViewPart::components)
    }
}

/// An iterator over the objects of one object type in a [`View`], with their components: see
/// [`ComponentSlices::iter`].
pub struct ComponentSlicesIter<'v, L: ComponentList> {
    slices: ComponentSlices<'v, L>,
    /// The index and the components of each object that is left.
    ///
    /// Zipped slice iterators and not positions: `zip` tests once per object whether one is
    /// left, where reading every slice at a position tests once per slice, and a loop with
    /// several end tests is not vectorised (rustc 1.100.1).
    objects: Zip<std::slice::Iter<'v, ObjectIndexInObjectContainer>, L::Iter<'v>>,
}

impl<'v, L: ComponentList> Iterator for ComponentSlicesIter<'v, L> {
    type Item = (ObjectIndex, L::Refs<'v>);

    // Always inlined, for the reason given at `ViewIter::next`.
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        let (index, components) = self.objects.next()?;
        let source = self.slices.source;
        let (_position, components) = L::refs_of(components, self.slices.slices, source);

        Some((
            ObjectIndex::new(source.object_container_index, *index),
            components,
        ))
    }
}

/// An iterator over the objects of a [`View`], with their components.
pub struct ViewIter<'v, L: ComponentList> {
    slices: ViewSlices<'v, L>,
    /// The objects that are left of the object type whose objects are being yielded.
    current_part: Option<ComponentSlicesIter<'v, L>>,
}

impl<'v, L: ComponentList> Iterator for ViewIter<'v, L> {
    type Item = (ObjectIndex, L::Refs<'v>);

    // Always inlined: left to the compiler's estimate, `next` is not inlined for lists of 4 or
    // more components that are iterated in several loops, and then every object costs a call
    // that returns its components through memory (4 to 7 times slower, rustc 1.100.1).
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(objects) = &mut self.current_part
                && let Some(object) = objects.next()
            {
                return Some(object);
            }

            // Without this hint the compiler keeps the loop's values, the caller's included,
            // on the stack: a load and a store per object (15 to 25% slower, rustc 1.100.1).
            std::hint::cold_path();
            self.current_part = Some(self.slices.next()?.iter());
        }
    }

    // One loop per object type, which a loop over `next` can't be. Without it, the methods
    // built on `fold` (`for_each`, `sum`, `count`) are about 2 times slower (rustc 1.100.1).
    #[inline]
    fn fold<B, F>(mut self, init: B, mut f: F) -> B
    where
        F: FnMut(B, Self::Item) -> B,
    {
        let mut accumulator = init;

        if let Some(objects) = self.current_part.take() {
            for object in objects {
                accumulator = f(accumulator, object);
            }
        }
        for slices in self.slices {
            for object in slices.iter() {
                accumulator = f(accumulator, object);
            }
        }

        accumulator
    }
}
