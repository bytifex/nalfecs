use std::{
    any::{Any, TypeId},
    iter::{Enumerate, Zip},
    marker::PhantomData,
    ops::{Deref, Range},
};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentContainer, ComponentContainerId, ComponentMut, ComponentRef, OptionalComponent,
    OptionalComponentMut, OptionalComponentRef, OptionalComponentSlice,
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

/// Where an object container stores one component of a list.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentLocation {
    /// In the component container with this id, which holds the component type itself.
    Stored(ComponentContainerId),
    /// In the component container with this id, which holds `Option`s of the component type.
    StoredAsOption(ComponentContainerId),
    /// Nowhere: the object type has no such component.
    Missing,
}

impl ComponentLocation {
    pub(crate) fn component_container_id(self) -> Option<ComponentContainerId> {
        match self {
            Self::Stored(id) | Self::StoredAsOption(id) => Some(id),
            Self::Missing => None,
        }
    }
}

/// A component type `C` in a list: only object types that have a `C` are covered.
pub struct Required<C> {
    _component: PhantomData<fn() -> C>,
}

/// `Option<C>` in a list: every object type is covered, with a `C`, an `Option<C>`, or neither.
pub struct Optional<C> {
    _component: PhantomData<fn() -> C>,
}

/// One entry of a [`ComponentList`]: [`Required`] or [`Optional`].
pub trait ComponentListItem: sealed::SealedItem + 'static {
    /// The component of one object for reading.
    type Ref<'v>;

    /// The component of one object for writing.
    type Mut<'m>;

    /// The component of every object of one object type, for reading.
    type Slice<'v>: Copy;

    /// Like [`Slice`](Self::Slice), for writing.
    #[doc(hidden)]
    type SliceMut<'m>;

    /// Where an object container stores the component, or `None` if the entry doesn't cover
    /// the object container. `component_container_id` returns the id of the object
    /// container's component container of a type, if it has one.
    #[doc(hidden)]
    fn locate(
        component_container_id: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
    ) -> Option<ComponentLocation>;

    /// `component_container` is the component container at `location`, if there is one.
    /// Returns `None` if it doesn't fit `location`.
    #[doc(hidden)]
    fn slice<'v>(
        location: ComponentLocation,
        component_container: Option<&'v dyn Any>,
    ) -> Option<Self::Slice<'v>>;

    /// The component at `position`, or `None` if the slice is shorter than that.
    ///
    /// `source` is the object container the slice comes from.
    #[doc(hidden)]
    fn at<'v>(
        slice: Self::Slice<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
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

    /// `component` is what the iterator of `slice` yielded at `position`. `source` is the
    /// object container the slice comes from.
    #[doc(hidden)]
    fn component_ref<'v>(
        component: Self::Component<'v>,
        slice: Self::Slice<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
    ) -> Self::Ref<'v>;

    /// `component_container` is the component container at `location`, if there is one.
    /// Returns `None` if it doesn't fit `location`.
    #[doc(hidden)]
    fn slice_mut<'m>(
        location: ComponentLocation,
        component_container: Option<&'m mut dyn Any>,
    ) -> Option<Self::SliceMut<'m>>;

    /// The component at `position`, or `None` if the slice is shorter than that. What is
    /// written through it counts as changed at `tick`.
    #[doc(hidden)]
    fn at_mut<'s>(
        slice: &'s mut Self::SliceMut<'_>,
        position: usize,
        tick: Tick,
    ) -> Option<Self::Mut<'s>>;
}

impl<C: 'static> ComponentListItem for Required<C> {
    type Ref<'v> = ComponentRef<'v, C>;
    type Mut<'m> = ComponentMut<'m, C>;
    type Slice<'v> = ComponentSlice<'v, C>;
    type SliceMut<'m> = ComponentSliceMut<'m, C>;

    fn locate(
        component_container_id: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
    ) -> Option<ComponentLocation> {
        Some(ComponentLocation::Stored(component_container_id(
            TypeId::of::<C>(),
        )?))
    }

    fn slice<'v>(
        location: ComponentLocation,
        component_container: Option<&'v dyn Any>,
    ) -> Option<Self::Slice<'v>> {
        let ComponentLocation::Stored(id) = location else {
            return None;
        };

        ComponentSlice::of(component_container?, id)
    }

    #[inline]
    fn at<'v>(
        slice: Self::Slice<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
    ) -> Option<Self::Ref<'v>> {
        slice.at(position, source)
    }

    type Component<'v> = &'v C;
    type Iter<'v> = std::slice::Iter<'v, C>;

    #[inline]
    fn iter<'v>(slice: Self::Slice<'v>) -> Self::Iter<'v> {
        slice.as_slice().iter()
    }

    #[inline]
    fn component_ref<'v>(
        component: Self::Component<'v>,
        slice: Self::Slice<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
    ) -> Self::Ref<'v> {
        slice.component_ref(component, position, source)
    }

    fn slice_mut<'m>(
        location: ComponentLocation,
        component_container: Option<&'m mut dyn Any>,
    ) -> Option<Self::SliceMut<'m>> {
        let ComponentLocation::Stored(_id) = location else {
            return None;
        };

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
}

/// The components of type `C` of every object of one object type, for reading.
///
/// It derefs to the slice of them. [`ComponentSlices`](crate::ComponentSlices) says which
/// object each position belongs to.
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

impl<'v, C> ComponentSlice<'v, C> {
    /// The components. Unlike what the deref gives, the slice can outlive `self`.
    pub fn as_slice(&self) -> &'v [C] {
        self.components
    }
}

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

    /// The component at `position`. `source` is the object container the slice comes from.
    #[inline]
    fn at(self, position: usize, source: &'v ComponentSource<'v>) -> Option<ComponentRef<'v, C>> {
        Some(self.component_ref(self.components.get(position)?, position, source))
    }

    /// `component` is the component at `position`. `source` is the object container the slice
    /// comes from.
    #[inline]
    fn component_ref(
        self,
        component: &'v C,
        position: usize,
        source: &'v ComponentSource<'v>,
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

impl<C> Deref for ComponentSlice<'_, C> {
    type Target = [C];

    fn deref(&self) -> &[C] {
        self.components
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

/// Like [`OptionalComponentSlice`], for writing.
#[doc(hidden)]
pub enum OptionalSliceMut<'m, C> {
    Present(ComponentSliceMut<'m, C>),
    Optional(ComponentSliceMut<'m, Option<C>>),
    Absent,
}

impl<C: 'static> ComponentListItem for Optional<C> {
    type Ref<'v> = OptionalComponentRef<'v, C>;
    type Mut<'m> = OptionalComponentMut<'m, C>;
    type Slice<'v> = OptionalComponentSlice<'v, C>;
    type SliceMut<'m> = OptionalSliceMut<'m, C>;

    fn locate(
        component_container_id: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
    ) -> Option<ComponentLocation> {
        let location = if let Some(id) = component_container_id(TypeId::of::<C>()) {
            ComponentLocation::Stored(id)
        } else if let Some(id) = component_container_id(TypeId::of::<Option<C>>()) {
            ComponentLocation::StoredAsOption(id)
        } else {
            ComponentLocation::Missing
        };

        Some(location)
    }

    fn slice<'v>(
        location: ComponentLocation,
        component_container: Option<&'v dyn Any>,
    ) -> Option<Self::Slice<'v>> {
        Some(match location {
            ComponentLocation::Stored(id) => {
                OptionalComponent::Present(ComponentSlice::of(component_container?, id)?)
            }
            ComponentLocation::StoredAsOption(id) => {
                OptionalComponent::Optional(ComponentSlice::of(component_container?, id)?)
            }
            ComponentLocation::Missing => OptionalComponent::Absent,
        })
    }

    #[inline]
    fn at<'v>(
        slice: Self::Slice<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
    ) -> Option<Self::Ref<'v>> {
        Some(match slice {
            OptionalComponent::Present(slice) => {
                OptionalComponent::Present(slice.at(position, source)?)
            }
            OptionalComponent::Optional(slice) => {
                OptionalComponent::Optional(slice.at(position, source)?)
            }
            OptionalComponent::Absent => OptionalComponent::Absent,
        })
    }

    // A range and not the slice's own iterator: the slice is one of two types, and only an
    // iterator of one type keeps `zip` from checking every slice per object.
    type Component<'v> = usize;
    type Iter<'v> = Range<usize>;

    #[inline]
    fn iter<'v>(slice: Self::Slice<'v>) -> Self::Iter<'v> {
        match slice {
            OptionalComponent::Present(slice) => 0..slice.len(),
            OptionalComponent::Optional(slice) => 0..slice.len(),
            OptionalComponent::Absent => 0..usize::MAX,
        }
    }

    #[inline]
    fn component_ref<'v>(
        _component: Self::Component<'v>,
        slice: Self::Slice<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
    ) -> Self::Ref<'v> {
        // The range ends where the slice ends, so `at` finds the component.
        match slice {
            OptionalComponent::Present(slice) => slice
                .at(position, source)
                .map_or(OptionalComponent::Absent, OptionalComponent::Present),
            OptionalComponent::Optional(slice) => slice
                .at(position, source)
                .map_or(OptionalComponent::Absent, OptionalComponent::Optional),
            OptionalComponent::Absent => OptionalComponent::Absent,
        }
    }

    fn slice_mut<'m>(
        location: ComponentLocation,
        component_container: Option<&'m mut dyn Any>,
    ) -> Option<Self::SliceMut<'m>> {
        Some(match location {
            ComponentLocation::Stored(_id) => {
                OptionalSliceMut::Present(ComponentSliceMut::of(component_container?)?)
            }
            ComponentLocation::StoredAsOption(_id) => {
                OptionalSliceMut::Optional(ComponentSliceMut::of(component_container?)?)
            }
            ComponentLocation::Missing => OptionalSliceMut::Absent,
        })
    }

    #[inline]
    fn at_mut<'s>(
        slice: &'s mut Self::SliceMut<'_>,
        position: usize,
        tick: Tick,
    ) -> Option<Self::Mut<'s>> {
        Some(match slice {
            OptionalSliceMut::Present(slice) => {
                OptionalComponent::Present(slice.at_mut(position, tick)?)
            }
            OptionalSliceMut::Optional(slice) => {
                OptionalComponent::Optional(slice.at_mut(position, tick)?)
            }
            OptionalSliceMut::Absent => OptionalComponent::Absent,
        })
    }
}

/// A list of component types, in a type: `()` is the empty list, and `(Head, Tail)` is the
/// entry `Head` followed by the list `Tail`.
///
/// [`component_types!`](crate::component_types) builds such a list,
/// [`ComponentList!`](crate::ComponentList!) names its type, and
/// [`components!`](crate::components) is the pattern for [`Refs`](Self::Refs),
/// [`Muts`](Self::Muts) and [`Slices`](Self::Slices).
pub trait ComponentList: sealed::Sealed + 'static {
    /// The components of one object for reading, nested like the list.
    type Refs<'v>;

    /// The components of one object for writing, nested like the list.
    type Muts<'m>;

    /// The components of every object of one object type for reading, nested like the list.
    type Slices<'v>: Copy;

    /// Like [`Slices`](Self::Slices), for writing.
    #[doc(hidden)]
    type SlicesMut<'m>;

    /// Appends to `locations` where an object container stores each component of the list, in
    /// list order. Returns `None` if the list doesn't cover the object container.
    /// `component_container_id` returns the id of the object container's component container
    /// of a type, if it has one.
    #[doc(hidden)]
    fn locate(
        component_container_id: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
        locations: &mut SboVec<ComponentLocation, 8>,
    ) -> Option<()>;

    /// Takes one location per entry from `component_containers`, in list order, each with
    /// the component container at that location, if there is one. Returns `None` if a
    /// component container doesn't fit its location.
    #[doc(hidden)]
    fn slices<'v>(
        component_containers: &mut impl Iterator<Item = (ComponentLocation, Option<&'v dyn Any>)>,
    ) -> Option<Self::Slices<'v>>;

    /// The components at `position` of each slice, or `None` if a slice is shorter than that.
    ///
    /// `source` is the object container the slices come from.
    #[doc(hidden)]
    fn refs<'v>(
        slices: Self::Slices<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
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

    /// The position and the index of the object that the iterator of `slices` yielded
    /// `components` for, and its components. `source` is the object container the slices
    /// come from.
    #[doc(hidden)]
    fn refs_of<'v>(
        components: Self::Components<'v>,
        slices: Self::Slices<'v>,
        source: &'v ComponentSource<'v>,
    ) -> (usize, &'v ObjectIndexInObjectContainer, Self::Refs<'v>);

    /// Like [`slices`](Self::slices), for writing.
    #[doc(hidden)]
    fn slices_mut<'m>(
        component_containers: &mut impl Iterator<Item = (ComponentLocation, Option<&'m mut dyn Any>)>,
    ) -> Option<Self::SlicesMut<'m>>;

    /// The components at `position` of each slice, or `None` if a slice is shorter than that.
    /// What is written through them counts as changed at `tick`.
    #[doc(hidden)]
    fn muts<'s>(
        slices: &'s mut Self::SlicesMut<'_>,
        position: usize,
        tick: Tick,
    ) -> Option<Self::Muts<'s>>;
}

impl ComponentList for () {
    type Refs<'v> = ();
    type Muts<'m> = ();
    type Slices<'v> = ();
    type SlicesMut<'m> = ();

    fn locate(
        _component_container_id: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
        _locations: &mut SboVec<ComponentLocation, 8>,
    ) -> Option<()> {
        Some(())
    }

    fn slices<'v>(
        _component_containers: &mut impl Iterator<Item = (ComponentLocation, Option<&'v dyn Any>)>,
    ) -> Option<Self::Slices<'v>> {
        Some(())
    }

    #[inline]
    fn refs<'v>(
        _slices: Self::Slices<'v>,
        _position: usize,
        _source: &'v ComponentSource<'v>,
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
    fn refs_of<'v>(
        (position, index): Self::Components<'v>,
        _slices: Self::Slices<'v>,
        _source: &'v ComponentSource<'v>,
    ) -> (usize, &'v ObjectIndexInObjectContainer, Self::Refs<'v>) {
        (position, index, ())
    }

    fn slices_mut<'m>(
        _component_containers: &mut impl Iterator<Item = (ComponentLocation, Option<&'m mut dyn Any>)>,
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
}

impl<Head: ComponentListItem, Tail: ComponentList> ComponentList for (Head, Tail) {
    type Refs<'v> = (Head::Ref<'v>, Tail::Refs<'v>);
    type Muts<'m> = (Head::Mut<'m>, Tail::Muts<'m>);
    type Slices<'v> = (Head::Slice<'v>, Tail::Slices<'v>);
    type SlicesMut<'m> = (Head::SliceMut<'m>, Tail::SlicesMut<'m>);

    fn locate(
        component_container_id: &mut impl FnMut(TypeId) -> Option<ComponentContainerId>,
        locations: &mut SboVec<ComponentLocation, 8>,
    ) -> Option<()> {
        locations.push(Head::locate(component_container_id)?);
        Tail::locate(component_container_id, locations)
    }

    fn slices<'v>(
        component_containers: &mut impl Iterator<Item = (ComponentLocation, Option<&'v dyn Any>)>,
    ) -> Option<Self::Slices<'v>> {
        let (location, component_container) = component_containers.next()?;

        Some((
            Head::slice(location, component_container)?,
            Tail::slices(component_containers)?,
        ))
    }

    #[inline]
    fn refs<'v>(
        (head, tail): Self::Slices<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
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
    fn refs_of<'v>(
        (head_component, tail_components): Self::Components<'v>,
        (head, tail): Self::Slices<'v>,
        source: &'v ComponentSource<'v>,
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
        component_containers: &mut impl Iterator<Item = (ComponentLocation, Option<&'m mut dyn Any>)>,
    ) -> Option<Self::SlicesMut<'m>> {
        let (location, component_container) = component_containers.next()?;

        Some((
            Head::slice_mut(location, component_container)?,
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
}

mod sealed {
    use super::{ComponentListItem, Optional, Required};

    pub trait Sealed {}

    impl Sealed for () {}
    impl<Head: ComponentListItem, Tail: Sealed> Sealed for (Head, Tail) {}

    pub trait SealedItem {}

    impl<C> SealedItem for Required<C> {}
    impl<C> SealedItem for Optional<C> {}
}

/// Builds a list of component types, e.g. for
/// [`Container::view_descriptor`](crate::Container::view_descriptor).
///
/// An entry written as `Option<C>` is optional: the list then also covers object types that
/// have an `Option<C>` component instead of a `C`, and object types that have neither. Each
/// object yields an [`OptionalComponent`] for it.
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
/// as the type of a field that holds a [`ViewDescriptor`](crate::ViewDescriptor).
///
/// It takes what [`component_types!`](crate::component_types) takes, and names the type of the
/// list that `component_types!` builds from it.
///
/// The type it names is deeply nested. Written inside another type, as in
/// `ViewDescriptor<ComponentList![..]>`, clippy's `type_complexity` lint reports it; behind a
/// type alias it doesn't.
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
    (Option<$component_type:ty> $(, $($tail:tt)*)?) => {
        ($crate::Optional<$component_type>, $crate::ComponentList![$($($tail)*)?])
    };
    ($component_type:ty $(, $($tail:tt)*)?) => {
        ($crate::Required<$component_type>, $crate::ComponentList![$($($tail)*)?])
    };
}

/// The pattern for the components of one object, or for the slices of one object type, as a
/// view hands them out: one pattern per entry of the view's list, in the same order.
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
