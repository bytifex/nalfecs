use crate::{ComponentList, Object, Required};

/// An object type with a component of type `C`.
///
/// `#[nalfecs::object]` implements it for the type of each field.
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no component of type `{C}`",
    label = "a view on `{Self}` needs a `{C}` component"
)]
pub trait HasComponent<C>: Object {}

/// A list of component types that covers the object type `T`: `T` has every component that the
/// list requires.
pub trait Covers<T>: ComponentList + sealed::Sealed<T> {}

impl<T> Covers<T> for () {}

impl<T, C, Tail> Covers<T> for (Required<C>, Tail)
where
    T: HasComponent<C>,
    C: 'static,
    Tail: Covers<T>,
{
}

mod sealed {
    use crate::Required;

    pub trait Sealed<T> {}

    impl<T> Sealed<T> for () {}
    impl<T, C, Tail> Sealed<T> for (Required<C>, Tail) {}
}
