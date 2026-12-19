use std::{
    any::{Any, TypeId},
    marker::PhantomData,
};

use crate::{
    ComponentContainer, ComponentContainerId, ComponentMut, ComponentRef,
    component_ref::ComponentSource,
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

/// A list of component types, in a type: `()` is the empty list, and `(Head, Tail)` is the
/// component type `Head` followed by the list `Tail`.
///
/// [`component_types!`](crate::component_types) builds such a list, and
/// [`components!`](crate::components) is the pattern for [`Refs`](Self::Refs) and
/// [`Muts`](Self::Muts).
pub trait ComponentList: sealed::Sealed + 'static {
    /// The components of one object for reading, nested like the list.
    type Refs<'v>;

    /// The components of one object for writing, nested like the list.
    type Muts<'m>;

    /// The components of every object of one object container, nested like the list.
    #[doc(hidden)]
    type Slices<'v>: Copy;

    /// Like [`Slices`](Self::Slices), for writing.
    #[doc(hidden)]
    type SlicesMut<'m>;

    /// Calls `visit` with each component type of the list, in list order.
    #[doc(hidden)]
    fn component_types(visit: &mut impl FnMut(TypeId));

    /// Takes one `ComponentContainer` per component type from `component_containers`, in list
    /// order, each with its id. Returns `None` if one is missing or stores another component
    /// type.
    #[doc(hidden)]
    fn slices<'v>(
        component_containers: &mut impl Iterator<Item = (ComponentContainerId, &'v dyn Any)>,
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

    /// Takes one `ComponentContainer` per component type from `component_containers`, in list
    /// order. Returns `None` if one is missing or stores another component type.
    #[doc(hidden)]
    fn slices_mut<'m>(
        component_containers: &mut impl Iterator<Item = &'m mut dyn Any>,
    ) -> Option<Self::SlicesMut<'m>>;

    /// The components at `position` of each slice, or `None` if a slice is shorter than that.
    #[doc(hidden)]
    fn muts<'s>(slices: &'s mut Self::SlicesMut<'_>, position: usize) -> Option<Self::Muts<'s>>;
}

impl ComponentList for () {
    type Refs<'v> = ();
    type Muts<'m> = ();
    type Slices<'v> = ();
    type SlicesMut<'m> = ();

    fn component_types(_visit: &mut impl FnMut(TypeId)) {}

    fn slices<'v>(
        _component_containers: &mut impl Iterator<Item = (ComponentContainerId, &'v dyn Any)>,
    ) -> Option<Self::Slices<'v>> {
        Some(())
    }

    fn refs<'v>(
        _slices: Self::Slices<'v>,
        _position: usize,
        _source: &'v ComponentSource<'v>,
    ) -> Option<Self::Refs<'v>> {
        Some(())
    }

    fn slices_mut<'m>(
        _component_containers: &mut impl Iterator<Item = &'m mut dyn Any>,
    ) -> Option<Self::SlicesMut<'m>> {
        Some(())
    }

    fn muts<'s>(_slices: &'s mut Self::SlicesMut<'_>, _position: usize) -> Option<Self::Muts<'s>> {
        Some(())
    }
}

impl<Head: 'static, Tail: ComponentList> ComponentList for (Head, Tail) {
    type Refs<'v> = (ComponentRef<'v, Head>, Tail::Refs<'v>);
    type Muts<'m> = (ComponentMut<'m, Head>, Tail::Muts<'m>);
    type Slices<'v> = ((&'v [Head], ComponentContainerId), Tail::Slices<'v>);
    type SlicesMut<'m> = (&'m mut [Head], Tail::SlicesMut<'m>);

    fn component_types(visit: &mut impl FnMut(TypeId)) {
        visit(TypeId::of::<Head>());
        Tail::component_types(visit);
    }

    fn slices<'v>(
        component_containers: &mut impl Iterator<Item = (ComponentContainerId, &'v dyn Any)>,
    ) -> Option<Self::Slices<'v>> {
        let (id, component_container) = component_containers.next()?;
        let head = component_container
            .downcast_ref::<ComponentContainer<Head>>()?
            .as_slice();

        Some(((head, id), Tail::slices(component_containers)?))
    }

    fn refs<'v>(
        ((head, id), tail): Self::Slices<'v>,
        position: usize,
        source: &'v ComponentSource<'v>,
    ) -> Option<Self::Refs<'v>> {
        Some((
            ComponentRef::new(head.get(position)?, source, position, id),
            Tail::refs(tail, position, source)?,
        ))
    }

    fn slices_mut<'m>(
        component_containers: &mut impl Iterator<Item = &'m mut dyn Any>,
    ) -> Option<Self::SlicesMut<'m>> {
        let head = component_containers
            .next()?
            .downcast_mut::<ComponentContainer<Head>>()?
            .as_mut_slice();

        Some((head, Tail::slices_mut(component_containers)?))
    }

    fn muts<'s>(
        (head, tail): &'s mut Self::SlicesMut<'_>,
        position: usize,
    ) -> Option<Self::Muts<'s>> {
        Some((
            ComponentMut::new(head.get_mut(position)?),
            Tail::muts(tail, position)?,
        ))
    }
}

mod sealed {
    pub trait Sealed {}

    impl Sealed for () {}
    impl<Head, Tail: Sealed> Sealed for (Head, Tail) {}
}

/// Builds a list of component types, e.g. for
/// [`Container::view_descriptor`](crate::Container::view_descriptor).
///
/// ```
/// # struct Position;
/// # struct Health;
/// let component_types = nalfecs::component_types!(Position, Health);
/// # let _: nalfecs::ComponentTypes<(Position, (Health, ()))> = component_types;
/// ```
#[macro_export]
macro_rules! component_types {
    ($($component_type:ty),* $(,)?) => {
        $crate::ComponentTypes::<$crate::__component_list!($($component_type),*)>::new()
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __component_list {
    () => { () };
    ($head:ty $(, $tail:ty)*) => {
        ($head, $crate::__component_list!($($tail),*))
    };
}

/// The pattern for the components of one object, as a view hands them out: one pattern per
/// component type of the view's list, in the same order.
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
