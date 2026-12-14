//! The component lists of typed view descriptors: which components a view
//! reads and writes, as a type, so that the macros reading a view are
//! checked against it when they are compiled.

use std::marker::PhantomData;

use crate::component_access::ComponentAccess;

/// The components of a view, as a type: what
/// [`type_descriptors!`](crate::type_descriptors) makes, for
/// [`Container::view_descriptor`](crate::Container::view_descriptor).
///
/// `L` is a list of [`Read`], [`Write`], [`OptionalRead`] and
/// [`OptionalWrite`] entries, nested so that it can be of any length:
/// `type_descriptors!(<A, mut B, ?C>)` is a `ComponentList<(Read<A>,
/// (Write<B>, (OptionalRead<C>, ())))>`, which
/// [`component_list!`](crate::component_list)`(<A, mut B, ?C>)` writes. The
/// views of it have the same type parameter, which the macros check their
/// component list against.
pub struct ComponentList<L>(PhantomData<fn() -> L>);

impl<L: AccessList> ComponentList<L> {
    /// The component list `L`; usually written with
    /// [`type_descriptors!`](crate::type_descriptors).
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<L: AccessList> Default for ComponentList<L> {
    fn default() -> Self {
        Self::new()
    }
}

impl<L> Clone for ComponentList<L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L> Copy for ComponentList<L> {}

impl<L> std::fmt::Debug for ComponentList<L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(std::any::type_name::<Self>())
    }
}

/// Reads `T` components, shared with other views reading them: `A` in a
/// component list.
pub struct Read<T>(PhantomData<fn() -> T>);

/// Writes `T` components, exclusively: `mut A` (or `track mut A`) in a
/// component list.
pub struct Write<T>(PhantomData<fn() -> T>);

/// Reads `T` components where the object type has them: `?A` in a component
/// list. The view also covers object types without `T`, and yields `None`
/// for their objects; without `?`, it only covers object types that have
/// it.
///
/// The component is only locked in the object types that have it, but adds
/// and removes of any object type the view covers stay pending until the
/// view is dropped (see [Concurrency](crate#concurrency)).
pub struct OptionalRead<T>(PhantomData<fn() -> T>);

/// Writes `T` components where the object type has them: `?mut A` (or
/// `?track mut A`) in a component list. See [`OptionalRead`].
pub struct OptionalWrite<T>(PhantomData<fn() -> T>);

mod sealed {
    pub trait Sealed {}
}

/// One entry of a component list: [`Read`], [`Write`], [`OptionalRead`] or
/// [`OptionalWrite`].
pub trait Access: sealed::Sealed {
    #[doc(hidden)]
    fn access() -> ComponentAccess;
}

/// An entry that only reads: [`Read`] or [`OptionalRead`].
pub trait ReadAccess: Access {}

impl<T: 'static> sealed::Sealed for Read<T> {}
impl<T: 'static> Access for Read<T> {
    fn access() -> ComponentAccess {
        ComponentAccess::immutable::<T>()
    }
}
impl<T: 'static> ReadAccess for Read<T> {}

impl<T: 'static> sealed::Sealed for Write<T> {}
impl<T: 'static> Access for Write<T> {
    fn access() -> ComponentAccess {
        ComponentAccess::mutable::<T>()
    }
}

impl<T: 'static> sealed::Sealed for OptionalRead<T> {}
impl<T: 'static> Access for OptionalRead<T> {
    fn access() -> ComponentAccess {
        ComponentAccess::immutable::<T>().optional()
    }
}
impl<T: 'static> ReadAccess for OptionalRead<T> {}

impl<T: 'static> sealed::Sealed for OptionalWrite<T> {}
impl<T: 'static> Access for OptionalWrite<T> {
    fn access() -> ComponentAccess {
        ComponentAccess::mutable::<T>().optional()
    }
}

/// A component list: one or more [`Access`]es, nested like `(A, (B, (C,
/// ())))`, so it can be of any length. Write it with
/// [`component_list!`](crate::component_list).
pub trait AccessList: sealed::Sealed + 'static {
    #[doc(hidden)]
    fn accesses() -> Vec<ComponentAccess> {
        let mut accesses = Vec::new();
        Self::push_accesses(&mut accesses);
        accesses
    }

    #[doc(hidden)]
    fn push_accesses(accesses: &mut Vec<ComponentAccess>);
}

/// The rest of a component list after an entry: `()` at the end, or another
/// entry followed by the rest.
pub trait AccessListTail: sealed::Sealed + 'static {
    #[doc(hidden)]
    fn push_accesses(accesses: &mut Vec<ComponentAccess>);
}

/// A component list that only reads, as removal subscriptions need: every
/// entry is a [`ReadAccess`].
pub trait ReadOnlyAccessList: AccessList {}

/// The rest of a component list that only reads.
pub trait ReadOnlyAccessListTail: AccessListTail {}

impl sealed::Sealed for () {}
impl AccessListTail for () {
    fn push_accesses(_accesses: &mut Vec<ComponentAccess>) {}
}
impl ReadOnlyAccessListTail for () {}

impl<H: Access + 'static, T: AccessListTail> sealed::Sealed for (H, T) {}

impl<H: Access + 'static, T: AccessListTail> AccessListTail for (H, T) {
    fn push_accesses(accesses: &mut Vec<ComponentAccess>) {
        accesses.push(H::access());
        T::push_accesses(accesses);
    }
}

impl<H: ReadAccess + 'static, T: ReadOnlyAccessListTail> ReadOnlyAccessListTail for (H, T) {}

/// A list is not empty: an entry, then the rest.
impl<H: Access + 'static, T: AccessListTail> AccessList for (H, T) {
    fn push_accesses(accesses: &mut Vec<ComponentAccess>) {
        <Self as AccessListTail>::push_accesses(accesses);
    }
}

impl<H: ReadAccess + 'static, T: ReadOnlyAccessListTail> ReadOnlyAccessList for (H, T) {}
