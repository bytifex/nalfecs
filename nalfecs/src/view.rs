use std::{convert::Infallible, iter::Sum, marker::PhantomData, ops::ControlFlow};

use bytifex_utils::containers::sbo_vec::SboVec;
use parking_lot::{RecursiveRwLock, RecursiveRwLockReadGuard};

use crate::{
    ComponentList, ObjectIndex, ObjectIndexInObjectContainer, WouldBlock,
    component_list::ObjectsVisitor, component_ref::ComponentSource, container::ContainerShared,
    lock_scope::ViewScope, object_container::ObjectContainer, view_descriptor::ViewDescriptorPart,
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

        part.components::<L>().get(position)
    }

    /// Iterates over the object types of the view, with the objects of each type.
    ///
    /// [`for_each`](Self::for_each) and the other methods that visit the objects are loops
    /// over it. It is for what a closure can't do, such as a loop with `break`.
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
    /// # use nalfecs::{Container, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # container.try_add(Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// let view = container.view(&descriptor);
    /// view.for_each(|_index, components!(position, velocity)| {
    ///     let moved = position.0 + velocity.0;
    ///     position.update_later(move |position| position.0 = moved);
    /// });
    /// ```
    pub fn for_each<'v>(&'v self, mut f: impl FnMut(ObjectIndex, L::Refs<'v>)) {
        let ControlFlow::Continue(()) = self.try_fold((), move |(), index, components| {
            f(index, components);
            ControlFlow::<Infallible>::Continue(())
        });
    }

    /// Calls `f` for each object of the view, with what it returned for the object before
    /// and the object's index and components. `f` gets `init` for the first object.
    ///
    /// Returns what `f` returned for the last object, or `init` if the view has no objects.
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
        let ControlFlow::Continue(accumulator) =
            self.try_fold(init, move |accumulator, index, components| {
                ControlFlow::<Infallible, B>::Continue(f(accumulator, index, components))
            });

        accumulator
    }

    /// The sum of what `f` returns for the objects of the view.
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
    /// let sum: f32 = view.sum(|_index, components!(position, velocity)| position.0 * velocity.0);
    /// # assert_eq!(sum, 2.0);
    /// ```
    pub fn sum<'v, S, T>(&'v self, f: impl FnMut(ObjectIndex, L::Refs<'v>) -> T) -> S
    where
        S: Sum<T> + Sum<S>,
    {
        // The sum of each object type's objects, and then the sum of those. `f` goes into
        // each loop and comes back, for the reason given at `try_fold`.
        let mut f = Some(f);
        self.object_types()
            .map(|object_type| {
                let (sum, returned) = object_type.visit(SumOf {
                    f: f.take()
                        .expect("the closure came back from the loop before"),
                    _sum: PhantomData::<fn() -> S>,
                });
                f = Some(returned);

                sum
            })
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
    /// # use nalfecs::{Container, component_types, components};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Bullet { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with_container_of::<Bullet>().build();
    /// # container.try_add(Bullet { position: Position(1.0), velocity: Velocity(2.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position, Velocity));
    /// let view = container.view(&descriptor);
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
        self.search(move |index, components| {
            if predicate(index, components) {
                ControlFlow::Break((index, components))
            } else {
                ControlFlow::Continue(())
            }
        })
        .break_value()
    }

    /// Whether `predicate` returns `true` for an object of the view.
    ///
    /// The objects after the first such object are not visited.
    pub fn any<'v>(&'v self, mut predicate: impl FnMut(ObjectIndex, L::Refs<'v>) -> bool) -> bool {
        self.search(move |index, components| {
            if predicate(index, components) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .is_break()
    }

    /// Whether `predicate` returns `true` for every object of the view.
    ///
    /// The objects after the first one that it returns `false` for are not visited.
    pub fn all<'v>(&'v self, mut predicate: impl FnMut(ObjectIndex, L::Refs<'v>) -> bool) -> bool {
        self.search(move |index, components| {
            if predicate(index, components) {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })
        .is_continue()
    }

    /// Calls `f` for each object of the view, with what it returned for the object before
    /// (`init` for the first object), until it returns `Break`.
    ///
    /// One loop per object type, and each loop reads the components without a check per
    /// object: see [`ViewObjectType::visit`].
    ///
    /// `f` goes into each loop by value and comes back. Behind a reference, the compiler
    /// can't tell what `f` writes from the components that the loop reads, and a loop over 5
    /// or more components is then not vectorised (rustc 1.100.1).
    fn try_fold<'v, B, R, F>(&'v self, init: B, mut f: F) -> ControlFlow<R, B>
    where
        F: FnMut(B, ObjectIndex, L::Refs<'v>) -> ControlFlow<R, B>,
    {
        let mut accumulator = init;
        for object_type in self.object_types() {
            let (flow, returned) = object_type.visit(TryFold { accumulator, f });
            f = returned;
            accumulator = flow?;
        }

        ControlFlow::Continue(accumulator)
    }

    /// Calls `f` for each object of the view, until it returns `Break`.
    ///
    /// A loop that can stop early is 7% slower in the way of [`try_fold`](Self::try_fold)
    /// than over [`ViewObjectType::iter`]. A list with an optional entry gains more than that
    /// from reading it without a check; other lists gain nothing, so they get the loop over
    /// the iterator (rustc 1.100.1).
    fn search<'v, R>(
        &'v self,
        mut f: impl FnMut(ObjectIndex, L::Refs<'v>) -> ControlFlow<R>,
    ) -> ControlFlow<R> {
        if L::HAS_OPTIONAL {
            return self.try_fold((), move |(), index, components| f(index, components));
        }

        for object_type in self.object_types() {
            for (index, components) in object_type.iter() {
                f(index, components)?;
            }
        }

        ControlFlow::Continue(())
    }
}

/// Folds the objects of one object type, until the closure returns `Break`, and hands the
/// closure back.
struct TryFold<B, F> {
    accumulator: B,
    f: F,
}

impl<B, R, Refs, F> ObjectsVisitor<(ObjectIndex, Refs)> for TryFold<B, F>
where
    F: FnMut(B, ObjectIndex, Refs) -> ControlFlow<R, B>,
{
    type Output = (ControlFlow<R, B>, F);

    fn visit<I: Iterator>(
        self,
        objects: I,
        object: impl Fn(I::Item) -> (ObjectIndex, Refs),
    ) -> Self::Output {
        let Self {
            mut accumulator,
            mut f,
        } = self;
        for item in objects {
            let (index, components) = object(item);
            accumulator = match f(accumulator, index, components) {
                ControlFlow::Continue(accumulator) => accumulator,
                ControlFlow::Break(result) => return (ControlFlow::Break(result), f),
            };
        }

        (ControlFlow::Continue(accumulator), f)
    }
}

/// Sums up what the closure returns for the objects of one object type, and hands the closure
/// back.
struct SumOf<F, S> {
    f: F,
    _sum: PhantomData<fn() -> S>,
}

impl<S, T, Refs, F> ObjectsVisitor<(ObjectIndex, Refs)> for SumOf<F, S>
where
    F: FnMut(ObjectIndex, Refs) -> T,
    S: Sum<T>,
{
    type Output = (S, F);

    fn visit<I: Iterator>(
        self,
        objects: I,
        object: impl Fn(I::Item) -> (ObjectIndex, Refs),
    ) -> Self::Output {
        let mut f = self.f;
        let sum = objects
            .map(|item| {
                let (index, components) = object(item);
                f(index, components)
            })
            .sum();

        (sum, f)
    }
}

/// Hands on the objects of one object type with their indices in the container.
struct WithObjectIndices<V> {
    object_container_index: crate::ObjectContainerIndex,
    visitor: V,
}

impl<'v, Refs, V> ObjectsVisitor<(usize, &'v ObjectIndexInObjectContainer, Refs)>
    for WithObjectIndices<V>
where
    V: ObjectsVisitor<(ObjectIndex, Refs)>,
{
    type Output = V::Output;

    fn visit<I: Iterator>(
        self,
        objects: I,
        object: impl Fn(I::Item) -> (usize, &'v ObjectIndexInObjectContainer, Refs),
    ) -> Self::Output {
        let object_container_index = self.object_container_index;

        self.visitor.visit(objects, move |item| {
            let (_position, index, components) = object(item);

            (ObjectIndex::new(object_container_index, *index), components)
        })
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
    fn components<L: ComponentList>(&self) -> ViewObjectType<'_, L> {
        let mut component_containers = self.descriptor.component_locations.iter().map(|location| {
            let component_container = location
                .component_container_id()
                .and_then(|id| self.source.objects.component_container(id));

            (*location, component_container)
        });

        ViewObjectType {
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

    /// The components of the object at `position`, or `None` if there are fewer objects.
    fn get(&self, position: usize) -> Option<L::Refs<'v>> {
        L::refs(self.slices, position, self.source)
    }

    /// Calls `visitor` with an iterator over the objects, with their components.
    ///
    /// Unlike [`iter`](Self::iter), whose type is the same for every object type, this
    /// iterator's type depends on how the object type stores the optional entries of the
    /// list. A loop over it finds that out once and not for every object, which makes it 2
    /// times faster where the object type has the component (rustc 1.100.1).
    fn visit<V>(&self, visitor: V) -> V::Output
    where
        V: ObjectsVisitor<(ObjectIndex, L::Refs<'v>)>,
    {
        L::visit_objects(
            self.slices,
            self.indices,
            self.source,
            WithObjectIndices {
                object_container_index: self.source.object_container_index,
                visitor,
            },
        )
    }

    /// Iterates over the objects, with their components.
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
