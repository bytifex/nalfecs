use std::{
    any::{Any, TypeId},
    marker::PhantomData,
};

use crate::{
    ComponentContainer, ComponentContainerId, ComponentRef, component_ref::ComponentSource,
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
/// [`components!`](crate::components) is the pattern for [`Refs`](Self::Refs).
pub trait ComponentList: sealed::Sealed + 'static {
    /// The components of one object, nested like the list.
    type Refs<'v>;

    /// The components of every object of one object container, nested like the list.
    #[doc(hidden)]
    type Slices<'v>: Copy;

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
}

impl ComponentList for () {
    type Refs<'v> = ();
    type Slices<'v> = ();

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
}

impl<Head: 'static, Tail: ComponentList> ComponentList for (Head, Tail) {
    type Refs<'v> = (ComponentRef<'v, Head>, Tail::Refs<'v>);
    type Slices<'v> = ((&'v [Head], ComponentContainerId), Tail::Slices<'v>);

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
