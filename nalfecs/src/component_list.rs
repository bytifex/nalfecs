//! The component lists of typed view descriptors: which components a view
//! reads and writes, as a type, so that the macros reading a view are
//! checked against it when they are compiled.

use std::marker::PhantomData;

use std::any::Any;

use parking_lot::{MappedRwLockReadGuard, MappedRwLockWriteGuard};

use crate::{
    __private::WriteBatchBox,
    ComponentContainer, ComponentContainerMut, ObjectIndexInObjectContainer,
    component_access::ComponentAccess,
    object_container_view::{ComponentContainerGuard, ReadGuard},
    writes::{ComponentBuffer, ComponentWrites, ReadComponents, WritePool},
};

/// The components of a view, as a type: what
/// [`type_descriptors!`](crate::type_descriptors) makes, for
/// [`Container::view_descriptor`](crate::Container::view_descriptor).
///
/// `L` is a list of [`Read`], [`Write`], [`OptionalRead`] and
/// [`OptionalWrite`] entries, nested so that it can be of any length:
/// `type_descriptors!(<A, mut B, ?C>)` is a `ComponentList<(Read<A>,
/// (Write<B>, (OptionalRead<C>, ())))>`, which
/// [`component_list!`](macro@crate::component_list)`(<A, mut B, ?C>)` writes. The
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
///
/// A view's part holds the lock guard of each entry already cast to its
/// component container type, so reaching a component costs no type check.
pub trait Access: sealed::Sealed {
    /// The lock guard of the entry's component container.
    #[doc(hidden)]
    type Guard<'a>;
    /// What a view's part hands out for the entry: `&ComponentContainer<T>`,
    /// [`ComponentContainerMut<T>`], or an `Option` of them.
    #[doc(hidden)]
    type Ref<'b>;
    /// The buffer of the writes made through a view's handles: for read
    /// components; written ones are written in place.
    #[doc(hidden)]
    type Writes: Default;

    #[doc(hidden)]
    fn access() -> ComponentAccess;

    /// The writes buffered in `writes`, to commit, if there are any.
    #[doc(hidden)]
    fn take_writes(writes: &mut Self::Writes) -> Option<WriteBatchBox>;

    /// Casts the guard locked for the entry. `None` only for an optional
    /// component the object type does not have.
    #[doc(hidden)]
    fn guard(guard: Option<ComponentContainerGuard<'_>>) -> Self::Guard<'_>;

    #[doc(hidden)]
    fn get<'b, 'a: 'b>(
        guard: &'b mut Self::Guard<'a>,
        writes: &'b Self::Writes,
        pool: &'b WritePool,
        indices: &'b [ObjectIndexInObjectContainer],
    ) -> Self::Ref<'b>;

    /// The component container, for access by position in the list.
    #[doc(hidden)]
    fn any<'b, 'a: 'b>(guard: &'b Self::Guard<'a>) -> Option<&'b dyn Any>;

    /// The component container, if the entry writes it.
    #[doc(hidden)]
    fn any_mut<'b, 'a: 'b>(guard: &'b mut Self::Guard<'a>) -> Option<&'b mut dyn Any>;
}

/// The guard of an entry the view reads.
fn read_guard<T: 'static>(guard: ComponentContainerGuard<'_>) -> ReadGuard<'_, T> {
    match guard {
        ComponentContainerGuard::Immutable(guard) => {
            ReadGuard::Owned(MappedRwLockReadGuard::map(guard, |container| {
                container
                    .downcast_ref()
                    .expect("the component container of the entry")
            }))
        }
        ComponentContainerGuard::Shared(guard) => ReadGuard::Shared(guard),
        ComponentContainerGuard::Mutable(_) => unreachable!("read entries are locked for reading"),
    }
}

/// The guard of an entry the view writes.
fn write_guard<T: 'static>(
    guard: ComponentContainerGuard<'_>,
) -> MappedRwLockWriteGuard<'_, ComponentContainer<T>> {
    match guard {
        ComponentContainerGuard::Mutable(guard) => {
            MappedRwLockWriteGuard::map(guard, |container| {
                container
                    .downcast_mut()
                    .expect("the component container of the entry")
            })
        }
        _ => unreachable!("written entries are locked for writing"),
    }
}

const PRESENT: &str = "a required component is present in every object type of the view";

/// An entry that only reads: [`Read`] or [`OptionalRead`].
pub trait ReadAccess: Access {}

impl<T: Send + 'static> sealed::Sealed for Read<T> {}
impl<T: Send + 'static> Access for Read<T> {
    type Guard<'a> = ReadGuard<'a, T>;
    type Ref<'b> = ReadComponents<'b, T>;
    type Writes = ComponentBuffer<T>;

    fn access() -> ComponentAccess {
        ComponentAccess::immutable::<T>()
    }

    fn take_writes(writes: &mut Self::Writes) -> Option<WriteBatchBox> {
        ComponentWrites::take(writes)
    }

    #[inline]
    fn guard(guard: Option<ComponentContainerGuard<'_>>) -> Self::Guard<'_> {
        read_guard(guard.expect(PRESENT))
    }

    #[inline(always)]
    fn get<'b, 'a: 'b>(
        guard: &'b mut Self::Guard<'a>,
        writes: &'b Self::Writes,
        pool: &'b WritePool,
        indices: &'b [ObjectIndexInObjectContainer],
    ) -> Self::Ref<'b> {
        ReadComponents::new(guard.get(), writes, pool, indices)
    }

    fn any<'b, 'a: 'b>(guard: &'b Self::Guard<'a>) -> Option<&'b dyn Any> {
        Some(guard.get())
    }

    fn any_mut<'b, 'a: 'b>(_guard: &'b mut Self::Guard<'a>) -> Option<&'b mut dyn Any> {
        None
    }
}
impl<T: Send + 'static> ReadAccess for Read<T> {}

impl<T: Send + 'static> sealed::Sealed for Write<T> {}
impl<T: Send + 'static> Access for Write<T> {
    type Guard<'a> = MappedRwLockWriteGuard<'a, ComponentContainer<T>>;
    type Ref<'b> = ComponentContainerMut<'b, T>;
    type Writes = ();

    fn access() -> ComponentAccess {
        ComponentAccess::mutable::<T>()
    }

    fn take_writes(_writes: &mut ()) -> Option<WriteBatchBox> {
        None
    }

    #[inline]
    fn guard(guard: Option<ComponentContainerGuard<'_>>) -> Self::Guard<'_> {
        write_guard(guard.expect(PRESENT))
    }

    #[inline(always)]
    fn get<'b, 'a: 'b>(
        guard: &'b mut Self::Guard<'a>,
        _writes: &'b (),
        _pool: &'b WritePool,
        _indices: &'b [ObjectIndexInObjectContainer],
    ) -> Self::Ref<'b> {
        ComponentContainerMut::new(guard)
    }

    fn any<'b, 'a: 'b>(guard: &'b Self::Guard<'a>) -> Option<&'b dyn Any> {
        Some(&**guard)
    }

    fn any_mut<'b, 'a: 'b>(guard: &'b mut Self::Guard<'a>) -> Option<&'b mut dyn Any> {
        Some(&mut **guard)
    }
}

impl<T: Send + 'static> sealed::Sealed for OptionalRead<T> {}
impl<T: Send + 'static> Access for OptionalRead<T> {
    type Guard<'a> = Option<ReadGuard<'a, T>>;
    type Ref<'b> = Option<ReadComponents<'b, T>>;
    type Writes = ComponentBuffer<T>;

    fn access() -> ComponentAccess {
        ComponentAccess::immutable::<T>().optional()
    }

    fn take_writes(writes: &mut Self::Writes) -> Option<WriteBatchBox> {
        ComponentWrites::take(writes)
    }

    #[inline]
    fn guard(guard: Option<ComponentContainerGuard<'_>>) -> Self::Guard<'_> {
        guard.map(read_guard)
    }

    #[inline(always)]
    fn get<'b, 'a: 'b>(
        guard: &'b mut Self::Guard<'a>,
        writes: &'b Self::Writes,
        pool: &'b WritePool,
        indices: &'b [ObjectIndexInObjectContainer],
    ) -> Self::Ref<'b> {
        guard
            .as_ref()
            .map(|guard| ReadComponents::new(guard.get(), writes, pool, indices))
    }

    fn any<'b, 'a: 'b>(guard: &'b Self::Guard<'a>) -> Option<&'b dyn Any> {
        Some(guard.as_ref()?.get())
    }

    fn any_mut<'b, 'a: 'b>(_guard: &'b mut Self::Guard<'a>) -> Option<&'b mut dyn Any> {
        None
    }
}
impl<T: Send + 'static> ReadAccess for OptionalRead<T> {}

impl<T: Send + 'static> sealed::Sealed for OptionalWrite<T> {}
impl<T: Send + 'static> Access for OptionalWrite<T> {
    type Guard<'a> = Option<MappedRwLockWriteGuard<'a, ComponentContainer<T>>>;
    type Ref<'b> = Option<ComponentContainerMut<'b, T>>;
    type Writes = ();

    fn access() -> ComponentAccess {
        ComponentAccess::mutable::<T>().optional()
    }

    fn take_writes(_writes: &mut ()) -> Option<WriteBatchBox> {
        None
    }

    #[inline]
    fn guard(guard: Option<ComponentContainerGuard<'_>>) -> Self::Guard<'_> {
        guard.map(write_guard)
    }

    #[inline(always)]
    fn get<'b, 'a: 'b>(
        guard: &'b mut Self::Guard<'a>,
        _writes: &'b (),
        _pool: &'b WritePool,
        _indices: &'b [ObjectIndexInObjectContainer],
    ) -> Self::Ref<'b> {
        guard.as_deref_mut().map(ComponentContainerMut::new)
    }

    fn any<'b, 'a: 'b>(guard: &'b Self::Guard<'a>) -> Option<&'b dyn Any> {
        Some(&**guard.as_ref()?)
    }

    fn any_mut<'b, 'a: 'b>(guard: &'b mut Self::Guard<'a>) -> Option<&'b mut dyn Any> {
        Some(&mut **guard.as_mut()?)
    }
}

/// A component list: one or more [`Access`]es, nested like `(A, (B, (C,
/// ())))`, so it can be of any length. Write it with
/// [`component_list!`](macro@crate::component_list).
pub trait AccessList: AccessListTail {
    #[doc(hidden)]
    fn accesses() -> Vec<ComponentAccess> {
        let mut accesses = Vec::new();
        Self::push_accesses(&mut accesses);
        accesses
    }
}

/// The rest of a component list after an entry: `()` at the end, or another
/// entry followed by the rest.
pub trait AccessListTail: sealed::Sealed + 'static {
    /// The guards of the entries, nested like the list.
    #[doc(hidden)]
    type Guards<'a>;
    /// What a view's part hands out for the entries, nested like the list.
    #[doc(hidden)]
    type Refs<'b>;
    /// The number of entries.
    #[doc(hidden)]
    type Writes: Default;
    #[doc(hidden)]
    const LEN: usize;

    #[doc(hidden)]
    fn push_accesses(accesses: &mut Vec<ComponentAccess>);

    /// Casts the guards locked for the entries, in list order.
    #[doc(hidden)]
    fn guards<'a>(
        guards: &mut impl Iterator<Item = Option<ComponentContainerGuard<'a>>>,
    ) -> Self::Guards<'a>;

    #[doc(hidden)]
    fn refs<'b, 'a: 'b>(
        guards: &'b mut Self::Guards<'a>,
        writes: &'b Self::Writes,
        pool: &'b WritePool,
        indices: &'b [ObjectIndexInObjectContainer],
    ) -> Self::Refs<'b>;

    /// Hands every batch of buffered writes to `commit`.
    #[doc(hidden)]
    fn take_writes(writes: &mut Self::Writes, commit: &mut dyn FnMut(WriteBatchBox));

    /// The component container of entry `index`.
    #[doc(hidden)]
    fn any<'b, 'a: 'b>(guards: &'b Self::Guards<'a>, index: usize) -> Option<&'b dyn Any>;

    /// The component container of entry `index`, if the entry writes it.
    #[doc(hidden)]
    fn any_mut<'b, 'a: 'b>(
        guards: &'b mut Self::Guards<'a>,
        index: usize,
    ) -> Option<&'b mut dyn Any>;
}

/// A component list that only reads, as removal subscriptions need: every
/// entry is a [`ReadAccess`].
pub trait ReadOnlyAccessList: AccessList {}

/// The rest of a component list that only reads.
pub trait ReadOnlyAccessListTail: AccessListTail {}

impl sealed::Sealed for () {}
impl AccessListTail for () {
    type Guards<'a> = ();
    type Refs<'b> = ();
    type Writes = ();
    const LEN: usize = 0;

    fn push_accesses(_accesses: &mut Vec<ComponentAccess>) {}

    #[inline(always)]
    fn guards<'a>(_guards: &mut impl Iterator<Item = Option<ComponentContainerGuard<'a>>>) {}

    #[inline(always)]
    fn refs<'b, 'a: 'b>(
        _guards: &'b mut (),
        _writes: &'b (),
        _pool: &'b WritePool,
        _indices: &'b [ObjectIndexInObjectContainer],
    ) {
    }

    fn take_writes(_writes: &mut (), _commit: &mut dyn FnMut(WriteBatchBox)) {}

    fn any<'b, 'a: 'b>(_guards: &'b (), _index: usize) -> Option<&'b dyn Any> {
        None
    }

    fn any_mut<'b, 'a: 'b>(_guards: &'b mut (), _index: usize) -> Option<&'b mut dyn Any> {
        None
    }
}
impl ReadOnlyAccessListTail for () {}

impl<H: Access + 'static, T: AccessListTail> sealed::Sealed for (H, T) {}

impl<H: Access + 'static, T: AccessListTail> AccessListTail for (H, T) {
    type Guards<'a> = (H::Guard<'a>, T::Guards<'a>);
    type Refs<'b> = (H::Ref<'b>, T::Refs<'b>);
    type Writes = (H::Writes, T::Writes);
    const LEN: usize = 1 + T::LEN;

    fn push_accesses(accesses: &mut Vec<ComponentAccess>) {
        accesses.push(H::access());
        T::push_accesses(accesses);
    }

    #[inline]
    fn guards<'a>(
        guards: &mut impl Iterator<Item = Option<ComponentContainerGuard<'a>>>,
    ) -> Self::Guards<'a> {
        let head = H::guard(guards.next().expect("a guard per entry"));
        (head, T::guards(guards))
    }

    #[inline(always)]
    fn refs<'b, 'a: 'b>(
        guards: &'b mut Self::Guards<'a>,
        writes: &'b Self::Writes,
        pool: &'b WritePool,
        indices: &'b [ObjectIndexInObjectContainer],
    ) -> Self::Refs<'b> {
        (
            H::get(&mut guards.0, &writes.0, pool, indices),
            T::refs(&mut guards.1, &writes.1, pool, indices),
        )
    }

    fn take_writes(writes: &mut Self::Writes, commit: &mut dyn FnMut(WriteBatchBox)) {
        if let Some(batch) = H::take_writes(&mut writes.0) {
            commit(batch);
        }
        T::take_writes(&mut writes.1, commit);
    }

    fn any<'b, 'a: 'b>(guards: &'b Self::Guards<'a>, index: usize) -> Option<&'b dyn Any> {
        match index {
            0 => H::any(&guards.0),
            _ => T::any(&guards.1, index - 1),
        }
    }

    fn any_mut<'b, 'a: 'b>(
        guards: &'b mut Self::Guards<'a>,
        index: usize,
    ) -> Option<&'b mut dyn Any> {
        match index {
            0 => H::any_mut(&mut guards.0),
            _ => T::any_mut(&mut guards.1, index - 1),
        }
    }
}

impl<H: ReadAccess + 'static, T: ReadOnlyAccessListTail> ReadOnlyAccessListTail for (H, T) {}

/// A list is not empty: an entry, then the rest.
impl<H: Access + 'static, T: AccessListTail> AccessList for (H, T) {}

impl<H: ReadAccess + 'static, T: ReadOnlyAccessListTail> ReadOnlyAccessList for (H, T) {}
