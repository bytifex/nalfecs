use std::{
    any::{Any, TypeId},
    iter::{Enumerate, Zip},
    marker::PhantomData,
};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentContainer, ComponentContainerId, ComponentMut, ComponentRef,
    component_ref::ComponentSource, object_index_in_object_container::ObjectIndexInObjectContainer,
    tick::Tick,
};

/// A list of component types, as [`component_types!`](crate::component_types) builds it.
pub struct ComponentTypes<L> {
    _component_list: PhantomData<fn() -> L>,
}

impl<L> ComponentTypes<L> {
    pub const fn new() -> Self {
        Self {
            _component_list: PhantomData,
        }
    }
}

impl<L> Default for ComponentTypes<L> {
    fn default() -> Self {
        Self::new()
    }
}

/// A component type `C` in a list: only object types that have a `C` are covered.
pub struct Required<C> {
    _component: PhantomData<fn() -> C>,
}

/// One entry of a [`ComponentList`].
pub trait ComponentListItem: sealed::SealedItem + 'static {
    /// The component of one object for reading.
    type Ref<'v>: Copy;

    /// The component of one object for writing.
    type Mut<'m>;

    /// The component of one object as a plain reference.
    type PlainRef<'r>: Copy;

    /// The component of every object of one object type, for reading.
    #[doc(hidden)]
    type Slice<'v>: Copy;

    /// Like [`Slice`](Self::Slice), for writing.
    #[doc(hidden)]
    type SliceMut<'m>;

    /// The id of the component container that an object container stores the component in,
    /// or `None` if the entry doesn't cover the object container. `id_of` returns the id of
    /// the object container's component container of a type, if it has one.
    #[doc(hidden)]
    fn component_container_id(
        id_of: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
    ) -> Option<ComponentContainerId>;

    /// The component among those of one object, or `None` if the object has none of the
    /// type. `component_of` returns the object's component of a type, if it has one.
    #[doc(hidden)]
    fn plain_ref<'r>(
        component_of: &mut impl FnMut(TypeId) -> Option<&'r dyn Any>,
    ) -> Option<Self::PlainRef<'r>>;

    /// `component_container` is the component container with the id `id`, if there is one.
    /// Returns `None` if it doesn't store the component.
    #[doc(hidden)]
    fn slice<'v>(
        id: ComponentContainerId,
        component_container: Option<&'v dyn Any>,
    ) -> Option<Self::Slice<'v>>;

    /// The first `len` components of `slice`, or `None` if it has fewer.
    #[doc(hidden)]
    fn cut<'v>(slice: Self::Slice<'v>, len: usize) -> Option<Self::Slice<'v>>;

    /// The component at `position`, or `None` if the slice is shorter than that.
    ///
    /// `source` is where the slice comes from.
    #[doc(hidden)]
    fn at<'v>(
        slice: Self::Slice<'v>,
        position: usize,
        source: ComponentSource<'v>,
    ) -> Option<Self::Ref<'v>>;

    /// What [`Iter`](Self::Iter) yields for one object.
    #[doc(hidden)]
    type Component<'v>;

    /// An iterator over a slice, of a kind that `zip` reads without a check per slice.
    #[doc(hidden)]
    type Iter<'v>: Iterator<Item = Self::Component<'v>>;

    /// Yields one item per position of `slice`, in order.
    #[doc(hidden)]
    fn iter<'v>(slice: Self::Slice<'v>) -> Self::Iter<'v>;

    /// Like [`iter`](Self::iter), for the positions from `start` up to `end` that the slice
    /// has.
    #[doc(hidden)]
    fn iter_range<'v>(slice: Self::Slice<'v>, start: usize, end: usize) -> Self::Iter<'v>;

    /// `component` is what the iterator of `slice` yielded at `position`. `source` is
    /// where the slice comes from.
    #[doc(hidden)]
    fn component_ref<'v>(
        component: Self::Component<'v>,
        slice: Self::Slice<'v>,
        position: usize,
        source: ComponentSource<'v>,
    ) -> Self::Ref<'v>;

    /// `component_container` is the component container of the component, if there is one.
    /// Returns `None` if it doesn't store the component.
    #[doc(hidden)]
    fn slice_mut<'m>(component_container: Option<&'m mut dyn Any>) -> Option<Self::SliceMut<'m>>;

    /// The component at `position`, or `None` if the slice is shorter than that. What is
    /// written through it counts as changed at `tick`.
    #[doc(hidden)]
    fn at_mut<'s>(
        slice: &'s mut Self::SliceMut<'_>,
        position: usize,
        tick: Tick,
    ) -> Option<Self::Mut<'s>>;

    /// The first `mid` components of `slice`, and the rest. A slice that is shorter than
    /// `mid` is the first part as a whole.
    #[doc(hidden)]
    fn split_slice_mut<'m>(
        slice: Self::SliceMut<'m>,
        mid: usize,
    ) -> (Self::SliceMut<'m>, Self::SliceMut<'m>);
}

impl<C: 'static> ComponentListItem for Required<C> {
    type Ref<'v> = ComponentRef<'v, C>;
    type Mut<'m> = ComponentMut<'m, C>;
    type PlainRef<'r> = &'r C;
    type Slice<'v> = ComponentSlice<'v, C>;
    type SliceMut<'m> = ComponentSliceMut<'m, C>;

    fn component_container_id(
        id_of: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
    ) -> Option<ComponentContainerId> {
        id_of(TypeId::of::<C>())
    }

    fn plain_ref<'r>(
        component_of: &mut impl FnMut(TypeId) -> Option<&'r dyn Any>,
    ) -> Option<Self::PlainRef<'r>> {
        component_of(TypeId::of::<C>())?.downcast_ref::<C>()
    }

    fn slice<'v>(
        id: ComponentContainerId,
        component_container: Option<&'v dyn Any>,
    ) -> Option<Self::Slice<'v>> {
        ComponentSlice::of(component_container?, id)
    }

    #[inline]
    fn cut<'v>(slice: Self::Slice<'v>, len: usize) -> Option<Self::Slice<'v>> {
        slice.cut(len)
    }

    #[inline]
    fn at<'v>(
        slice: Self::Slice<'v>,
        position: usize,
        source: ComponentSource<'v>,
    ) -> Option<Self::Ref<'v>> {
        slice.at(position, source)
    }

    type Component<'v> = &'v C;
    type Iter<'v> = std::slice::Iter<'v, C>;

    #[inline]
    fn iter<'v>(slice: Self::Slice<'v>) -> Self::Iter<'v> {
        slice.components.iter()
    }

    #[inline]
    fn iter_range<'v>(slice: Self::Slice<'v>, start: usize, end: usize) -> Self::Iter<'v> {
        let end = end.min(slice.components.len());

        slice.components.get(start..end).unwrap_or(&[]).iter()
    }

    #[inline]
    fn component_ref<'v>(
        component: Self::Component<'v>,
        slice: Self::Slice<'v>,
        position: usize,
        source: ComponentSource<'v>,
    ) -> Self::Ref<'v> {
        slice.component_ref(component, position, source)
    }

    fn slice_mut<'m>(component_container: Option<&'m mut dyn Any>) -> Option<Self::SliceMut<'m>> {
        ComponentSliceMut::of(component_container?)
    }

    #[inline]
    fn at_mut<'s>(
        slice: &'s mut Self::SliceMut<'_>,
        position: usize,
        tick: Tick,
    ) -> Option<Self::Mut<'s>> {
        slice.at_mut(position, tick)
    }

    fn split_slice_mut<'m>(
        slice: Self::SliceMut<'m>,
        mid: usize,
    ) -> (Self::SliceMut<'m>, Self::SliceMut<'m>) {
        slice.split_at(mid)
    }
}

/// The components of type `C` of every object of one object type, for reading.
#[doc(hidden)]
pub struct ComponentSlice<'v, C> {
    components: &'v [C],
    /// The ticks of the components' last changes, if the changes are tracked.
    changed_at: Option<&'v [Tick]>,
    /// The id of the component container that the components are in.
    component_container_id: ComponentContainerId,
}

impl<C> Clone for ComponentSlice<'_, C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C> Copy for ComponentSlice<'_, C> {}

impl<'v, C: 'static> ComponentSlice<'v, C> {
    /// `component_container` has the id `component_container_id` in its object container.
    /// Returns `None` if it is not a `ComponentContainer<C>`.
    fn of(
        component_container: &'v dyn Any,
        component_container_id: ComponentContainerId,
    ) -> Option<Self> {
        let component_container = component_container.downcast_ref::<ComponentContainer<C>>()?;

        Some(Self {
            components: component_container.as_slice(),
            changed_at: component_container.changed_at(),
            component_container_id,
        })
    }

    /// The first `len` components, or `None` if there are fewer.
    #[inline]
    fn cut(self, len: usize) -> Option<Self> {
        Some(Self {
            components: self.components.get(..len)?,
            changed_at: match self.changed_at {
                Some(changed_at) => Some(changed_at.get(..len)?),
                None => None,
            },
            component_container_id: self.component_container_id,
        })
    }

    /// The component at `position`. `source` is where the slice comes from.
    #[inline]
    fn at(self, position: usize, source: ComponentSource<'v>) -> Option<ComponentRef<'v, C>> {
        Some(self.component_ref(self.components.get(position)?, position, source))
    }

    /// `component` is the component at `position`. `source` is where the slice comes
    /// from.
    #[inline]
    fn component_ref(
        self,
        component: &'v C,
        position: usize,
        source: ComponentSource<'v>,
    ) -> ComponentRef<'v, C> {
        ComponentRef::new(
            component,
            self.changed_at
                .and_then(|changed_at| changed_at.get(position)),
            source,
            position,
            self.component_container_id,
        )
    }
}

/// Like [`ComponentSlice`], for writing.
#[doc(hidden)]
pub struct ComponentSliceMut<'m, C> {
    components: &'m mut [C],
    changed_at: Option<&'m mut [Tick]>,
}

impl<'m, C: 'static> ComponentSliceMut<'m, C> {
    /// Returns `None` if `component_container` is not a `ComponentContainer<C>`.
    fn of(component_container: &'m mut dyn Any) -> Option<Self> {
        let (components, changed_at) = component_container
            .downcast_mut::<ComponentContainer<C>>()?
            .split_mut();

        Some(Self {
            components,
            changed_at,
        })
    }

    /// The first `mid` components, and the rest. All of them are the first part if there
    /// are fewer.
    fn split_at(self, mid: usize) -> (Self, Self) {
        let (components, rest_of_components) =
            self.components.split_at_mut(mid.min(self.components.len()));
        let (changed_at, rest_of_changed_at) = match self.changed_at {
            Some(changed_at) => {
                let (changed_at, rest) = changed_at.split_at_mut(mid.min(changed_at.len()));
                (Some(changed_at), Some(rest))
            }
            None => (None, None),
        };

        (
            Self {
                components,
                changed_at,
            },
            Self {
                components: rest_of_components,
                changed_at: rest_of_changed_at,
            },
        )
    }

    /// The component at `position`. What is written through it counts as changed at `tick`.
    #[inline]
    fn at_mut(&mut self, position: usize, tick: Tick) -> Option<ComponentMut<'_, C>> {
        Some(ComponentMut::new(
            self.components.get_mut(position)?,
            self.changed_at
                .as_deref_mut()
                .and_then(|changed_at| changed_at.get_mut(position)),
            tick,
        ))
    }
}

/// A list of component types, in a type: `()` is the empty list, and `(Head, Tail)` is the
/// entry `Head` followed by the list `Tail`.
///
/// [`component_types!`](crate::component_types) builds such a list,
/// [`ComponentList!`](crate::ComponentList!) names its type, and
/// [`components!`](crate::components) is the pattern for [`Refs`](Self::Refs) and
/// [`Muts`](Self::Muts).
pub trait ComponentList: sealed::Sealed + 'static {
    /// The components of one object for reading, nested like the list.
    type Refs<'v>: Copy;

    /// The components of one object for writing, nested like the list.
    type Muts<'m>;

    /// The components of one object as plain references, nested like the list.
    type PlainRefs<'r>: Copy;

    /// The components of every object of one object type for reading, nested like the list.
    #[doc(hidden)]
    type Slices<'v>: Copy;

    /// Like [`Slices`](Self::Slices), for writing.
    #[doc(hidden)]
    type SlicesMut<'m>;

    /// Appends to `ids` the id of the component container that an object container stores
    /// each component of the list in, in list order. Returns `None` if the list doesn't cover
    /// the object container. `id_of` returns the id of the object container's component
    /// container of a type, if it has one.
    #[doc(hidden)]
    fn component_container_ids(
        id_of: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
        ids: &mut SboVec<ComponentContainerId, 8>,
    ) -> Option<()>;

    /// The components of the list among those of one object, or `None` if the object lacks
    /// one. `component_of` returns the object's component of a type, if it has one.
    #[doc(hidden)]
    fn plain_refs<'r>(
        component_of: &mut impl FnMut(TypeId) -> Option<&'r dyn Any>,
    ) -> Option<Self::PlainRefs<'r>>;

    /// Takes one item per entry from `component_containers`, in list order: the id of the
    /// entry's component container, and that component container, if there is one. Returns
    /// `None` if a component container doesn't store its entry's component.
    #[doc(hidden)]
    fn slices<'v>(
        component_containers: &mut impl Iterator<Item = (ComponentContainerId, Option<&'v dyn Any>)>,
    ) -> Option<Self::Slices<'v>>;

    /// The first `len` components of every slice, or `None` if a slice has fewer.
    #[doc(hidden)]
    fn cut<'v>(slices: Self::Slices<'v>, len: usize) -> Option<Self::Slices<'v>>;

    /// The components at `position` of each slice, or `None` if a slice is shorter than that.
    ///
    /// `source` is where the slices come from.
    #[doc(hidden)]
    fn refs<'v>(
        slices: Self::Slices<'v>,
        position: usize,
        source: ComponentSource<'v>,
    ) -> Option<Self::Refs<'v>>;

    /// What [`Iter`](Self::Iter) yields for one object: nested like the list, with the
    /// object's position and index in place of the innermost `()`.
    #[doc(hidden)]
    type Components<'v>;

    /// The iterators of the entries, zipped.
    #[doc(hidden)]
    type Iter<'v>: Iterator<Item = Self::Components<'v>>;

    /// Yields one item per object, in order, as long as every slice has one. `indices` are
    /// the indices of the objects.
    ///
    /// A loop over it has one end test per object where a loop over
    /// [`refs`](Self::refs) has one per slice.
    #[doc(hidden)]
    fn iter<'v>(
        slices: Self::Slices<'v>,
        indices: &'v [ObjectIndexInObjectContainer],
    ) -> Self::Iter<'v>;

    /// Like [`iter`](Self::iter), for the objects at the positions from `start` up to `end`.
    /// The positions that it yields are still those among all objects.
    #[doc(hidden)]
    fn iter_range<'v>(
        slices: Self::Slices<'v>,
        indices: &'v [ObjectIndexInObjectContainer],
        start: usize,
        end: usize,
    ) -> Self::Iter<'v>;

    /// The position and the index of the object that the iterator of `slices` yielded
    /// `components` for, and its components. `source` is where the slices come
    /// from.
    #[doc(hidden)]
    fn refs_of<'v>(
        components: Self::Components<'v>,
        slices: Self::Slices<'v>,
        source: ComponentSource<'v>,
    ) -> (usize, &'v ObjectIndexInObjectContainer, Self::Refs<'v>);

    /// Like [`slices`](Self::slices), for writing, and without the ids.
    #[doc(hidden)]
    fn slices_mut<'m>(
        component_containers: &mut impl Iterator<Item = Option<&'m mut dyn Any>>,
    ) -> Option<Self::SlicesMut<'m>>;

    /// The components at `position` of each slice, or `None` if a slice is shorter than that.
    /// What is written through them counts as changed at `tick`.
    #[doc(hidden)]
    fn muts<'s>(
        slices: &'s mut Self::SlicesMut<'_>,
        position: usize,
        tick: Tick,
    ) -> Option<Self::Muts<'s>>;

    /// The first `mid` components of every slice, and the rest of every slice.
    #[doc(hidden)]
    fn split_slices_mut<'m>(
        slices: Self::SlicesMut<'m>,
        mid: usize,
    ) -> (Self::SlicesMut<'m>, Self::SlicesMut<'m>);
}

impl ComponentList for () {
    type Refs<'v> = ();
    type Muts<'m> = ();
    type PlainRefs<'r> = ();
    type Slices<'v> = ();
    type SlicesMut<'m> = ();

    fn component_container_ids(
        _id_of: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
        _ids: &mut SboVec<ComponentContainerId, 8>,
    ) -> Option<()> {
        Some(())
    }

    fn plain_refs<'r>(
        _component_of: &mut impl FnMut(TypeId) -> Option<&'r dyn Any>,
    ) -> Option<Self::PlainRefs<'r>> {
        Some(())
    }

    fn slices<'v>(
        _component_containers: &mut impl Iterator<Item = (ComponentContainerId, Option<&'v dyn Any>)>,
    ) -> Option<Self::Slices<'v>> {
        Some(())
    }

    #[inline]
    fn cut<'v>(_slices: Self::Slices<'v>, _len: usize) -> Option<Self::Slices<'v>> {
        Some(())
    }

    #[inline]
    fn refs<'v>(
        _slices: Self::Slices<'v>,
        _position: usize,
        _source: ComponentSource<'v>,
    ) -> Option<Self::Refs<'v>> {
        Some(())
    }

    // The objects' indices are the innermost iterator, which makes the first component's the
    // outermost. `zip` reads an inner iterator at its own offset plus the position. The
    // compiler doesn't always see that the offset is 0, and then can't tell that a
    // component's address is not null: a loop over one component kept a test for that and
    // was not vectorised (rustc 1.100.1).
    type Components<'v> = (usize, &'v ObjectIndexInObjectContainer);
    type Iter<'v> = Enumerate<std::slice::Iter<'v, ObjectIndexInObjectContainer>>;

    #[inline]
    fn iter<'v>(
        _slices: Self::Slices<'v>,
        indices: &'v [ObjectIndexInObjectContainer],
    ) -> Self::Iter<'v> {
        indices.iter().enumerate()
    }

    #[inline]
    fn iter_range<'v>(
        _slices: Self::Slices<'v>,
        indices: &'v [ObjectIndexInObjectContainer],
        start: usize,
        end: usize,
    ) -> Self::Iter<'v> {
        let mut objects = indices[..end.min(indices.len())].iter().enumerate();
        // Skipped here and not sliced away, so that the positions count from the first
        // object. The entries of the list start at `start` of their slices instead: skipping
        // on their `zip` would give it an offset, with the cost described above.
        if let Some(last_skipped) = start.checked_sub(1) {
            objects.nth(last_skipped);
        }

        objects
    }

    #[inline]
    fn refs_of<'v>(
        (position, index): Self::Components<'v>,
        _slices: Self::Slices<'v>,
        _source: ComponentSource<'v>,
    ) -> (usize, &'v ObjectIndexInObjectContainer, Self::Refs<'v>) {
        (position, index, ())
    }

    fn slices_mut<'m>(
        _component_containers: &mut impl Iterator<Item = Option<&'m mut dyn Any>>,
    ) -> Option<Self::SlicesMut<'m>> {
        Some(())
    }

    #[inline]
    fn muts<'s>(
        _slices: &'s mut Self::SlicesMut<'_>,
        _position: usize,
        _tick: Tick,
    ) -> Option<Self::Muts<'s>> {
        Some(())
    }

    fn split_slices_mut<'m>(
        _slices: Self::SlicesMut<'m>,
        _mid: usize,
    ) -> (Self::SlicesMut<'m>, Self::SlicesMut<'m>) {
        ((), ())
    }
}

impl<Head: ComponentListItem, Tail: ComponentList> ComponentList for (Head, Tail) {
    type Refs<'v> = (Head::Ref<'v>, Tail::Refs<'v>);
    type Muts<'m> = (Head::Mut<'m>, Tail::Muts<'m>);
    type PlainRefs<'r> = (Head::PlainRef<'r>, Tail::PlainRefs<'r>);
    type Slices<'v> = (Head::Slice<'v>, Tail::Slices<'v>);
    type SlicesMut<'m> = (Head::SliceMut<'m>, Tail::SlicesMut<'m>);

    fn component_container_ids(
        id_of: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
        ids: &mut SboVec<ComponentContainerId, 8>,
    ) -> Option<()> {
        ids.push(Head::component_container_id(id_of)?);
        Tail::component_container_ids(id_of, ids)
    }

    fn plain_refs<'r>(
        component_of: &mut impl FnMut(TypeId) -> Option<&'r dyn Any>,
    ) -> Option<Self::PlainRefs<'r>> {
        Some((
            Head::plain_ref(component_of)?,
            Tail::plain_refs(component_of)?,
        ))
    }

    fn slices<'v>(
        component_containers: &mut impl Iterator<Item = (ComponentContainerId, Option<&'v dyn Any>)>,
    ) -> Option<Self::Slices<'v>> {
        let (id, component_container) = component_containers.next()?;

        Some((
            Head::slice(id, component_container)?,
            Tail::slices(component_containers)?,
        ))
    }

    #[inline]
    fn cut<'v>((head, tail): Self::Slices<'v>, len: usize) -> Option<Self::Slices<'v>> {
        Some((Head::cut(head, len)?, Tail::cut(tail, len)?))
    }

    #[inline]
    fn refs<'v>(
        (head, tail): Self::Slices<'v>,
        position: usize,
        source: ComponentSource<'v>,
    ) -> Option<Self::Refs<'v>> {
        Some((
            Head::at(head, position, source)?,
            Tail::refs(tail, position, source)?,
        ))
    }

    type Components<'v> = (Head::Component<'v>, Tail::Components<'v>);
    type Iter<'v> = Zip<Head::Iter<'v>, Tail::Iter<'v>>;

    #[inline]
    fn iter<'v>(
        (head, tail): Self::Slices<'v>,
        indices: &'v [ObjectIndexInObjectContainer],
    ) -> Self::Iter<'v> {
        Head::iter(head).zip(Tail::iter(tail, indices))
    }

    #[inline]
    fn iter_range<'v>(
        (head, tail): Self::Slices<'v>,
        indices: &'v [ObjectIndexInObjectContainer],
        start: usize,
        end: usize,
    ) -> Self::Iter<'v> {
        Head::iter_range(head, start, end).zip(Tail::iter_range(tail, indices, start, end))
    }

    #[inline]
    fn refs_of<'v>(
        (head_component, tail_components): Self::Components<'v>,
        (head, tail): Self::Slices<'v>,
        source: ComponentSource<'v>,
    ) -> (usize, &'v ObjectIndexInObjectContainer, Self::Refs<'v>) {
        let (position, index, tail_refs) = Tail::refs_of(tail_components, tail, source);

        (
            position,
            index,
            (
                Head::component_ref(head_component, head, position, source),
                tail_refs,
            ),
        )
    }

    fn slices_mut<'m>(
        component_containers: &mut impl Iterator<Item = Option<&'m mut dyn Any>>,
    ) -> Option<Self::SlicesMut<'m>> {
        let component_container = component_containers.next()?;

        Some((
            Head::slice_mut(component_container)?,
            Tail::slices_mut(component_containers)?,
        ))
    }

    #[inline]
    fn muts<'s>(
        (head, tail): &'s mut Self::SlicesMut<'_>,
        position: usize,
        tick: Tick,
    ) -> Option<Self::Muts<'s>> {
        Some((
            Head::at_mut(head, position, tick)?,
            Tail::muts(tail, position, tick)?,
        ))
    }

    fn split_slices_mut<'m>(
        (head, tail): Self::SlicesMut<'m>,
        mid: usize,
    ) -> (Self::SlicesMut<'m>, Self::SlicesMut<'m>) {
        let (head, rest_of_head) = Head::split_slice_mut(head, mid);
        let (tail, rest_of_tail) = Tail::split_slices_mut(tail, mid);

        ((head, tail), (rest_of_head, rest_of_tail))
    }
}

mod sealed {
    use super::{ComponentListItem, Required};

    pub trait Sealed {}

    impl Sealed for () {}
    impl<Head: ComponentListItem, Tail: Sealed> Sealed for (Head, Tail) {}

    pub trait SealedItem {}

    impl<C> SealedItem for Required<C> {}
}

/// Builds a list of component types, e.g. for
/// [`Container::view_descriptor`](crate::Container::view_descriptor).
///
/// A list covers the object types that have a component of every type in it. `Option<C>` is a
/// component type like any other: it stands for a field of the type `Option<C>`, and not for
/// "a `C`, if the object has one".
///
/// ```
/// # struct Position;
/// # struct Health;
/// # struct Color;
/// let component_types = nalfecs::component_types!(Position, Health, Option<Color>);
/// ```
#[macro_export]
macro_rules! component_types {
    ($($component_types:tt)*) => {
        $crate::ComponentTypes::<$crate::ComponentList![$($component_types)*]>::new()
    };
}

/// The type of a list of component types, for the places where a type has to be written, such
/// as the type of a field that holds a [`ViewDescriptor`](struct@crate::ViewDescriptor).
///
/// It takes what [`component_types!`](crate::component_types) takes, and names the type of the
/// list that `component_types!` builds from it.
///
/// The type it names is deeply nested. Written inside another type, as in
/// `ViewDescriptor<ComponentList![..]>`, clippy's `type_complexity` lint reports it; behind a
/// type alias it doesn't. [`ViewDescriptor!`](crate::ViewDescriptor!) names the whole type of a
/// view descriptor.
///
/// ```
/// # pub struct Position(pub f32);
/// # pub struct Color(pub u8);
/// use nalfecs::{ComponentList, Container, ViewDescriptor, component_types};
///
/// type Drawable = ComponentList![Position, Option<Color>];
///
/// struct Renderer {
///     drawable: ViewDescriptor<Drawable>,
/// }
///
/// let container = Container::builder().build();
/// let renderer = Renderer {
///     drawable: container.view_descriptor(component_types!(Position, Option<Color>)),
/// };
/// # let _ = renderer.drawable;
/// ```
#[macro_export]
macro_rules! ComponentList {
    () => { () };
    ($component_type:ty $(, $($tail:tt)*)?) => {
        ($crate::Required<$component_type>, $crate::ComponentList![$($($tail)*)?])
    };
}

/// The pattern for the components of one object, as a view hands them out: one pattern per
/// entry of the view's list, in the same order.
///
/// ```
/// # let components = (1, ("two", ()));
/// let nalfecs::components!(position, health) = components;
/// # assert_eq!((position, health), (1, "two"));
/// ```
#[macro_export]
macro_rules! components {
    () => { () };
    ($head:pat $(, $tail:pat)* $(,)?) => {
        ($head, $crate::components!($($tail),*))
    };
}
