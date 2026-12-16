//! Bulk updates: one closure, queued with
//! [`Container::update_all_later`](crate::Container::update_all_later), and
//! applied to every object of the object types a view descriptor covers,
//! when their queued operations are applied (see
//! `docs/design/deferred-writes.md`).
//!
//! Applying holds every lock of the object type for writing, so the closure
//! gets the components it reads as `&A`, and those it writes as
//! [`Mut<A>`](Mut): a tracked component is recorded as changed only if the
//! closure writes it. The loop runs over the component arrays directly, like
//! a view's `for_each`.

use std::{
    any::{Any, TypeId},
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
};

use crate::{
    __private::{ObjectPositions, OptionalComponents},
    ChangeTick, ComponentContainer, Mut, ObjectContainerIndex, ObjectIndex, OptionalRead,
    OptionalWrite, Read, TrackedIterMut, Write,
    component_list::AccessList,
    inline_vec::InlineVec,
    writes::Panic,
};

/// A component container of an object type, while its queued operations
/// are applied: locked for writing, for reading, or not at all.
#[doc(hidden)]
pub enum Slot<'a> {
    Mut(&'a mut dyn Any),
    Shared(&'a dyn Any),
    Empty,
}

impl Slot<'_> {
    /// The same container, borrowed for a shorter time.
    fn reborrow(&mut self) -> Slot<'_> {
        match self {
            Slot::Mut(container) => Slot::Mut(&mut **container),
            Slot::Shared(container) => Slot::Shared(*container),
            Slot::Empty => Slot::Empty,
        }
    }
}

/// The component containers of an object type, while queued operations are
/// applied: each with the type of its components, taken by the entries of a
/// bulk update's list, and by the batches of writes.
pub type ComponentSlots<'a> = [(TypeId, Slot<'a>)];

/// The slot of the `T` components in `slots`, if the object type has them.
fn slot_of<'s, 'a, T: 'static>(slots: &'s mut ComponentSlots<'a>) -> Option<&'s mut Slot<'a>> {
    let (_, slot) = slots
        .iter_mut()
        .find(|(type_id, _)| *type_id == TypeId::of::<T>())?;
    Some(slot)
}

/// Takes the container of the `T` components out of `slots`, for writing:
/// `None` if the object type does not have them, or they are not locked for
/// writing.
fn take<'a, T: 'static>(slots: &mut ComponentSlots<'a>) -> Option<&'a mut ComponentContainer<T>> {
    let slot = slot_of::<T>(slots)?;
    match std::mem::replace(slot, Slot::Empty) {
        Slot::Mut(container) => container.downcast_mut(),
        other => {
            *slot = other;
            None
        }
    }
}

/// The container of the `T` components in `slots`, for reading.
fn take_shared<'a, T: 'static>(
    slots: &mut ComponentSlots<'a>,
) -> Option<&'a ComponentContainer<T>> {
    let slot = slot_of::<T>(slots)?;
    match std::mem::replace(slot, Slot::Empty) {
        Slot::Mut(container) => (*container).downcast_ref(),
        Slot::Shared(container) => {
            *slot = Slot::Shared(container);
            container.downcast_ref()
        }
        Slot::Empty => None,
    }
}

/// An entry of a bulk update's component list: how it hands out its
/// component.
pub trait BulkAccess: crate::component_list::Access {
    /// The component container, borrowed for the update.
    #[doc(hidden)]
    type Container<'a>;
    /// The component of each object.
    #[doc(hidden)]
    type Iter<'a>: Iterator<Item = Self::Item<'a>>;
    /// What the closure gets for this entry.
    type Item<'a>;

    /// The container, from `slots`; `None` if a required component is
    /// missing (the object type is skipped).
    #[doc(hidden)]
    fn take<'a>(slots: &mut ComponentSlots<'a>) -> Option<Self::Container<'a>>;

    /// The component of each of the `len` objects, written ones recording
    /// `tick` when they are written.
    #[doc(hidden)]
    fn iter<'a>(container: Self::Container<'a>, len: usize, tick: ChangeTick) -> Self::Iter<'a>;
}

impl<T: Send + 'static> BulkAccess for Read<T> {
    type Container<'a> = &'a ComponentContainer<T>;
    type Iter<'a> = std::slice::Iter<'a, T>;
    type Item<'a> = &'a T;

    fn take<'a>(slots: &mut ComponentSlots<'a>) -> Option<Self::Container<'a>> {
        take_shared::<T>(slots)
    }

    fn iter<'a>(container: Self::Container<'a>, _len: usize, _tick: ChangeTick) -> Self::Iter<'a> {
        container.iter()
    }
}

impl<T: Send + 'static> BulkAccess for Write<T> {
    type Container<'a> = &'a mut ComponentContainer<T>;
    type Iter<'a> = TrackedIterMut<'a, T>;
    type Item<'a> = Mut<'a, T>;

    fn take<'a>(slots: &mut ComponentSlots<'a>) -> Option<Self::Container<'a>> {
        take::<T>(slots)
    }

    fn iter<'a>(container: Self::Container<'a>, _len: usize, tick: ChangeTick) -> Self::Iter<'a> {
        container.iter_tracked(tick)
    }
}

impl<T: Send + 'static> BulkAccess for OptionalRead<T> {
    type Container<'a> = Option<&'a ComponentContainer<T>>;
    type Iter<'a> = OptionalComponents<std::slice::Iter<'a, T>>;
    type Item<'a> = Option<&'a T>;

    fn take<'a>(slots: &mut ComponentSlots<'a>) -> Option<Self::Container<'a>> {
        Some(take_shared::<T>(slots))
    }

    fn iter<'a>(container: Self::Container<'a>, len: usize, _tick: ChangeTick) -> Self::Iter<'a> {
        OptionalComponents::new(container.map(ComponentContainer::iter), len)
    }
}

impl<T: Send + 'static> BulkAccess for OptionalWrite<T> {
    type Container<'a> = Option<&'a mut ComponentContainer<T>>;
    type Iter<'a> = OptionalComponents<TrackedIterMut<'a, T>>;
    type Item<'a> = Option<Mut<'a, T>>;

    fn take<'a>(slots: &mut ComponentSlots<'a>) -> Option<Self::Container<'a>> {
        Some(take::<T>(slots))
    }

    fn iter<'a>(container: Self::Container<'a>, len: usize, tick: ChangeTick) -> Self::Iter<'a> {
        OptionalComponents::new(container.map(|container| container.iter_tracked(tick)), len)
    }
}

/// A component list that bulk updates take: lists of up to 12 components.
/// The closure gets the object's index, then its components, in the order
/// of the list: `(ObjectIndex, &A, Mut<B>, Option<&C>)` for
/// `<A, mut B, ?C>`.
pub trait BulkList: AccessList {
    /// What the closure gets for each object.
    type Item<'a>;
    #[doc(hidden)]
    type Containers<'a>;

    #[doc(hidden)]
    fn take<'a>(slots: &mut ComponentSlots<'a>) -> Option<Self::Containers<'a>>;

    /// Calls `update` for each object, in storage order.
    #[doc(hidden)]
    fn run<'a, F: for<'x> Fn(Self::Item<'x>)>(
        containers: Self::Containers<'a>,
        object_container_index: ObjectContainerIndex,
        positions: &ObjectPositions,
        tick: ChangeTick,
        update: &F,
    );
}

/// The pattern of `a.zip(b).zip(c)`'s items: `((a, b), c)`.
macro_rules! zip_pattern {
    ($acc:tt;) => { $acc };
    ($acc:tt; $head:ident $(, $rest:ident)*) => { zip_pattern!(($acc, $head); $($rest),*) };
}

macro_rules! bulk_lists {
    ($($entry:ident $container:ident $iter:ident),+) => {
        impl<$($entry: BulkAccess + 'static),+> BulkList for bulk_lists!(@list $($entry),+) {
            type Item<'a> = (ObjectIndex, $($entry::Item<'a>,)+);
            type Containers<'a> = ($($entry::Container<'a>,)+);

            fn take<'a>(slots: &mut ComponentSlots<'a>) -> Option<Self::Containers<'a>> {
                Some(($($entry::take(slots)?,)+))
            }

            #[inline]
            fn run<'a, F: for<'x> Fn(Self::Item<'x>)>(
                containers: Self::Containers<'a>,
                object_container_index: ObjectContainerIndex,
                positions: &ObjectPositions,
                tick: ChangeTick,
                update: &F,
            ) {
                let len = positions.len();
                let ($($container,)+) = containers;
                // Zipped, like a view's `for_each`, so the loop needs no
                // check per component.
                positions
                    .indices()
                    .iter()
                    $(.zip($entry::iter($container, len, tick)))+
                    .for_each(|zip_pattern!(index; $($iter),+)| {
                        update((ObjectIndex::new(object_container_index, *index), $($iter,)+));
                    });
            }
        }
    };
    (@list $head:ident $(, $rest:ident)*) => { ($head, bulk_lists!(@list $($rest),*)) };
    (@list) => { () };
}

bulk_lists!(A a ia);
bulk_lists!(A a ia, B b ib);
bulk_lists!(A a ia, B b ib, C c ic);
bulk_lists!(A a ia, B b ib, C c ic, D d id);
bulk_lists!(A a ia, B b ib, C c ic, D d id, E e ie);
bulk_lists!(A a ia, B b ib, C c ic, D d id, E e ie, G g ig);
bulk_lists!(A a ia, B b ib, C c ic, D d id, E e ie, G g ig, H h ih);
bulk_lists!(A a ia, B b ib, C c ic, D d id, E e ie, G g ig, H h ih, I i ii);
bulk_lists!(A a ia, B b ib, C c ic, D d id, E e ie, G g ig, H h ih, I i ii, J j ij);
bulk_lists!(A a ia, B b ib, C c ic, D d id, E e ie, G g ig, H h ih, I i ii, J j ij, K k ik);
bulk_lists!(A a ia, B b ib, C c ic, D d id, E e ie, G g ig, H h ih, I i ii, J j ij, K k ik, M m im);
bulk_lists!(A a ia, B b ib, C c ic, D d id, E e ie, G g ig, H h ih, I i ii, J j ij, K k ik, M m im, N n in_);

/// A queued bulk update, of any component list and closure.
pub trait BulkUpdate: Send + Sync {
    /// Runs the closure for every object of the object type at
    /// `object_container_index`, whose objects are stored as `positions`
    /// says and whose component containers are in `slots`. Written tracked
    /// components record `tick`. A panic stops the loop, and goes to
    /// `panic`.
    #[doc(hidden)]
    fn apply(
        &self,
        object_container_index: ObjectContainerIndex,
        positions: &ObjectPositions,
        slots: &mut ComponentSlots<'_>,
        tick: ChangeTick,
        panic: &mut Panic,
    );
}

/// A bulk update of the list `L`, with the closure `F`.
pub(crate) struct Bulk<L, F> {
    update: F,
    _list: PhantomData<fn() -> L>,
}

impl<L, F> Bulk<L, F> {
    pub(crate) fn new(update: F) -> Self {
        Self {
            update,
            _list: PhantomData,
        }
    }
}

impl<L, F> BulkUpdate for Bulk<L, F>
where
    L: BulkList,
    F: for<'x> Fn(L::Item<'x>) + Send + Sync,
{
    fn apply(
        &self,
        object_container_index: ObjectContainerIndex,
        positions: &ObjectPositions,
        slots: &mut ComponentSlots<'_>,
        tick: ChangeTick,
        panic: &mut Panic,
    ) {
        // Taken from a borrow of the slots, so that the operations applied
        // after this one, in the same run, find them all again.
        let mut borrowed: InlineVec<(TypeId, Slot<'_>), 8> = slots
            .iter_mut()
            .map(|(type_id, slot)| (*type_id, slot.reborrow()))
            .collect();
        let Some(containers) = L::take(borrowed.as_mut_slice()) else {
            return;
        };
        let run = catch_unwind(AssertUnwindSafe(|| {
            L::run(
                containers,
                object_container_index,
                positions,
                tick,
                &self.update,
            );
        }));
        if let Err(error) = run {
            panic.get_or_insert(error);
        }
    }
}
