use std::sync::Arc;

use bytifex_utils::containers::sbo_vec::SboVec;
use parking_lot::{RwLock, RwLockReadGuard};

use crate::{
    ComponentList, ObjectContainerIndex, View, ViewDescriptor, WouldBlock,
    container::ContainerShared,
    object_container::ErasedObjects,
    session::SessionCore,
    tick::Tick,
    view::WhenLocked,
    view_descriptor::{ViewDescriptorOn, ViewDescriptorPart},
};

/// What a [`Session`](crate::Session) takes its views of: a view descriptor, or a list of them
/// as [`view_descriptors!`](macro@crate::view_descriptors) builds it.
///
/// In the place of a view descriptor, [`ViewDescriptor::on`] gives the view of one object
/// type only.
pub trait ViewDescriptors: sealed::Sealed {
    /// The view of the descriptor, or the views of the list's descriptors as a list in the
    /// same order, which the pattern [`views!`](crate::views) takes apart.
    type Views<'s>
    where
        Self: 's;

    /// Whether it is the list without a descriptor.
    #[doc(hidden)]
    const IS_EMPTY: bool = false;

    /// Whether every descriptor was created by the container of `locking`.
    #[doc(hidden)]
    fn are_created_by(&self, locking: &Locking<'_>) -> bool;

    /// The first object container at or after `from` that a descriptor covers.
    #[doc(hidden)]
    fn next_object_container(&self, from: ObjectContainerIndex) -> Option<ObjectContainerIndex>;

    /// Calls `visit` with every part of every descriptor.
    #[doc(hidden)]
    fn for_each_part(&self, visit: &mut impl FnMut(&ViewDescriptorPart));

    /// Locks every object container that a descriptor covers for reading: each once, in the
    /// order of their indices. Records the visit of every part, in the order of
    /// [`for_each_part`](Self::for_each_part).
    ///
    /// The locks and the visits are added to `locked`, which is empty. If it fails, `locked`
    /// has the locks taken until then, and dropping it releases them.
    ///
    /// The descriptors were created by the container of `locking`.
    #[doc(hidden)]
    fn lock<'a>(&self, locking: &Locking<'a>, locked: &mut Locked<'a>) -> Result<(), WouldBlock>;

    /// `locked` gives what the session recorded for each part, in the order of
    /// [`for_each_part`](Self::for_each_part). The views take theirs from its front.
    #[doc(hidden)]
    fn views<'s>(&'s self, locked: &mut LockedParts<'s>) -> Self::Views<'s>;
}

/// Where the object containers of a session are locked, and how.
pub struct Locking<'a> {
    pub(crate) container: &'a ContainerShared,
    pub(crate) when_locked: WhenLocked,
}

impl<'a> Locking<'a> {
    fn is_container(&self, container: &Arc<ContainerShared>) -> bool {
        std::ptr::eq(Arc::as_ptr(container), self.container)
    }

    /// Locks the object container at `index`.
    #[inline]
    fn lock(&self, index: ObjectContainerIndex) -> Result<LockedObjectContainer<'a>, WouldBlock> {
        let object_container = self
            .container
            .object_containers
            .get(index.position())
            .expect("the object container of a view descriptor's part exists");

        Ok(LockedObjectContainer {
            index,
            objects: read(object_container.objects(), self.when_locked)?,
        })
    }

    /// Locks the object containers of `parts`, which are the parts of one descriptor: they
    /// are in the order of their object containers, and no two are about the same one.
    ///
    /// The locks are added to `locked`. If it fails, `locked` has the locks taken until then.
    // Never inlined: `enter_blocking` is inlined into its caller, and this is the large part of it.
    #[inline(never)]
    fn lock_parts<'p>(
        &self,
        parts: impl Iterator<Item = &'p ViewDescriptorPart> + Clone,
        locked: &mut Locked<'a>,
    ) -> Result<(), WouldBlock> {
        let first = locked.object_containers.len();
        for part in parts.clone() {
            locked
                .object_containers
                .push(self.lock(part.object_container_index)?);
        }

        // Only now that no lock can fail: a session that is not entered is not a visit.
        // Read with the locks held, so that it covers every change made before them.
        let latest = self.container.clock.latest();
        for (offset, part) in parts.enumerate() {
            // The locks were taken in the order of the parts.
            locked.parts.push(LockedPart {
                last_visit: part.visit(latest),
                object_container: first + offset,
            });
        }

        Ok(())
    }

    /// Locks the object containers of `descriptors`, which may cover an object container
    /// several times, and in any order.
    ///
    /// The locks are added to `locked`. If it fails, `locked` has the locks taken until then.
    // Never inlined, for the reason given at `lock_parts`.
    #[inline(never)]
    fn lock_parts_of_all(
        &self,
        descriptors: &impl ViewDescriptors,
        locked: &mut Locked<'a>,
    ) -> Result<(), WouldBlock> {
        let mut from = ObjectContainerIndex::new(0);
        while let Some(index) = descriptors.next_object_container(from) {
            locked.object_containers.push(self.lock(index)?);
            from = ObjectContainerIndex::new(index.position() + 1);
        }

        // Only now that no lock can fail: a session that is not entered is not a visit.
        // Read with the locks held, so that it covers every change made before them.
        let latest = self.container.clock.latest();
        descriptors.for_each_part(&mut |part| {
            let object_container = locked
                .object_containers
                .iter()
                .position(|locked| locked.index == part.object_container_index)
                .expect("the object container of every part was locked above");

            locked.parts.push(LockedPart {
                last_visit: part.visit(latest),
                object_container,
            });
        });

        Ok(())
    }
}

fn read<T: ?Sized>(
    lock: &RwLock<T>,
    when_locked: WhenLocked,
) -> Result<RwLockReadGuard<'_, T>, WouldBlock> {
    match when_locked {
        WhenLocked::Wait => Ok(lock.read()),
        WhenLocked::GiveUp => lock.try_read().ok_or(WouldBlock),
    }
}

/// What a session has locked for reading.
#[derive(Default)]
pub struct Locked<'a> {
    /// One per object type that the session's descriptors cover, in the order of their
    /// indices.
    pub(crate) object_containers: SboVec<LockedObjectContainer<'a>, 8>,
    /// One per part of the descriptors, in the order of the parts.
    pub(crate) parts: SboVec<LockedPart, 8>,
}

impl<'a> Locked<'a> {
    /// The object container that `part`, one of `self.parts`, reads.
    #[inline]
    pub(crate) fn object_container(&self, part: &LockedPart) -> &LockedObjectContainer<'a> {
        &self.object_containers[part.object_container]
    }
}

/// An object container that a session reads.
pub struct LockedObjectContainer<'a> {
    pub(crate) index: ObjectContainerIndex,
    pub(crate) objects: RwLockReadGuard<'a, dyn ErasedObjects>,
}

/// What a session knows about one part of its descriptors: one object container that one
/// descriptor covers.
///
/// It holds no reference into the session, so that the session can keep it. Views and
/// component references point to it.
pub struct LockedPart {
    /// The tick of the latest round of changes that the previous view of the same part could
    /// see.
    pub(crate) last_visit: Tick,
    /// The position of the part's object container among the session's locked ones.
    object_container: usize,
}

/// What the views of a session are put together from.
pub struct LockedParts<'s> {
    pub(crate) session: &'s SessionCore<'s>,
    /// What the session recorded for the parts that no view has taken yet, in the order of
    /// the parts.
    pub(crate) parts: &'s [LockedPart],
}

impl ViewDescriptors for () {
    type Views<'s> = ();

    const IS_EMPTY: bool = true;

    fn are_created_by(&self, _locking: &Locking<'_>) -> bool {
        true
    }

    fn next_object_container(&self, _from: ObjectContainerIndex) -> Option<ObjectContainerIndex> {
        None
    }

    fn for_each_part(&self, _visit: &mut impl FnMut(&ViewDescriptorPart)) {}

    fn lock<'a>(&self, _locking: &Locking<'a>, _locked: &mut Locked<'a>) -> Result<(), WouldBlock> {
        Ok(())
    }

    fn views<'s>(&'s self, _locked: &mut LockedParts<'s>) -> Self::Views<'s> {}
}

impl<Head: ViewDescriptors, Tail: ViewDescriptors> ViewDescriptors for (Head, Tail) {
    type Views<'s>
        = (Head::Views<'s>, Tail::Views<'s>)
    where
        Self: 's;

    fn are_created_by(&self, locking: &Locking<'_>) -> bool {
        self.0.are_created_by(locking) && self.1.are_created_by(locking)
    }

    #[inline]
    fn next_object_container(&self, from: ObjectContainerIndex) -> Option<ObjectContainerIndex> {
        match (
            self.0.next_object_container(from),
            self.1.next_object_container(from),
        ) {
            (Some(head), Some(tail)) => Some(head.min(tail)),
            (head, tail) => head.or(tail),
        }
    }

    #[inline]
    fn for_each_part(&self, visit: &mut impl FnMut(&ViewDescriptorPart)) {
        self.0.for_each_part(visit);
        self.1.for_each_part(visit);
    }

    #[inline]
    fn lock<'a>(&self, locking: &Locking<'a>, locked: &mut Locked<'a>) -> Result<(), WouldBlock> {
        if Tail::IS_EMPTY {
            // A list of one entry covers what the entry covers, and one descriptor is locked
            // in one pass over its parts. The walk below is for descriptors that may cover an
            // object container several times between them.
            self.0.lock(locking, locked)
        } else {
            locking.lock_parts_of_all(self, locked)
        }
    }

    #[inline]
    fn views<'s>(&'s self, locked: &mut LockedParts<'s>) -> Self::Views<'s> {
        // The head first: `locked` gives the parts in the order of `for_each_part`.
        (self.0.views(locked), self.1.views(locked))
    }
}

impl<L: ComponentList> ViewDescriptors for &ViewDescriptor<L> {
    type Views<'s>
        = View<'s, L>
    where
        Self: 's;

    fn are_created_by(&self, locking: &Locking<'_>) -> bool {
        locking.is_container(&self.container)
    }

    #[inline]
    fn next_object_container(&self, from: ObjectContainerIndex) -> Option<ObjectContainerIndex> {
        // The parts are in the order of their object containers.
        self.parts
            .iter()
            .map(|part| part.object_container_index)
            .find(|index| *index >= from)
    }

    #[inline]
    fn for_each_part(&self, visit: &mut impl FnMut(&ViewDescriptorPart)) {
        self.parts.iter().for_each(visit);
    }

    #[inline]
    fn lock<'a>(&self, locking: &Locking<'a>, locked: &mut Locked<'a>) -> Result<(), WouldBlock> {
        locking.lock_parts(self.parts.iter(), locked)
    }

    #[inline]
    fn views<'s>(&'s self, locked: &mut LockedParts<'s>) -> Self::Views<'s> {
        View::new(&self.parts, locked)
    }
}

impl<L: ComponentList> ViewDescriptors for ViewDescriptorOn<'_, L> {
    type Views<'s>
        = View<'s, L>
    where
        Self: 's;

    fn are_created_by(&self, locking: &Locking<'_>) -> bool {
        locking.is_container(&self.descriptor.container)
    }

    #[inline]
    fn next_object_container(&self, from: ObjectContainerIndex) -> Option<ObjectContainerIndex> {
        self.parts()
            .iter()
            .map(|part| part.object_container_index)
            .find(|index| *index >= from)
    }

    #[inline]
    fn for_each_part(&self, visit: &mut impl FnMut(&ViewDescriptorPart)) {
        self.parts().iter().for_each(visit);
    }

    #[inline]
    fn lock<'a>(&self, locking: &Locking<'a>, locked: &mut Locked<'a>) -> Result<(), WouldBlock> {
        locking.lock_parts(self.parts().iter(), locked)
    }

    #[inline]
    fn views<'s>(&'s self, locked: &mut LockedParts<'s>) -> Self::Views<'s> {
        View::new(self.parts(), locked)
    }
}

mod sealed {
    use crate::{ViewDescriptor, view_descriptor::ViewDescriptorOn};

    pub trait Sealed {}

    impl Sealed for () {}
    impl<Head, Tail> Sealed for (Head, Tail) {}
    impl<L> Sealed for &ViewDescriptor<L> {}
    impl<L> Sealed for ViewDescriptorOn<'_, L> {}
}

/// A list of view descriptors for [`Container::enter_blocking`](crate::Container::enter_blocking),
/// of any length: `view_descriptors!(&bodies, &targets)`.
///
/// An entry is a reference to a [`ViewDescriptor`], or what [`ViewDescriptor::on`] returns.
/// The session's views come as a list in the same order, which [`views!`](crate::views) takes
/// apart.
///
/// ```
/// # use nalfecs::{Container, TaskGuard, component_types, view_descriptors, views};
/// # pub struct Position(pub f32);
/// # pub struct Health(pub u32);
/// # #[nalfecs::object]
/// # pub struct Ship { position: Position, health: Health }
/// # let container = Container::builder().with_container_of::<Ship>().build();
/// # let mut guard = TaskGuard::new();
/// let positions = container.view_descriptor(component_types!(Position));
/// let healths = container.view_descriptor(component_types!(Health));
///
/// let session = container.enter_blocking(&mut guard, view_descriptors!(&positions, &healths));
/// let views!(positions, healths) = session.views();
/// # assert!(positions.is_empty() && healths.is_empty());
/// ```
#[macro_export]
macro_rules! view_descriptors {
    () => { () };
    ($head:expr $(, $tail:expr)* $(,)?) => {
        ($head, $crate::view_descriptors!($($tail),*))
    };
}

/// The pattern for the views of a session that was entered with a list of view descriptors:
/// one name, or `_`, per descriptor of [`view_descriptors!`](macro@crate::view_descriptors), in the
/// same order.
///
/// Each name is bound to its view. The views hold no lock and need no dropping: the session
/// can end as soon as they are no longer used.
///
/// ```
/// # use nalfecs::{Container, TaskGuard, component_types, view_descriptors, views};
/// # pub struct Position(pub f32);
/// # pub struct Health(pub u32);
/// # #[nalfecs::object]
/// # pub struct Ship { position: Position, health: Health }
/// # let container = Container::builder().with_container_of::<Ship>().build();
/// # let mut guard = TaskGuard::new();
/// # let positions = container.view_descriptor(component_types!(Position));
/// # let healths = container.view_descriptor(component_types!(Health));
/// let session = container.enter_blocking(&mut guard, view_descriptors!(&positions, &healths));
/// let views!(positions, healths) = session.views();
/// let ships = positions.len() + healths.len();
/// drop(session);
/// # assert_eq!(ships, 0);
/// ```
#[macro_export]
macro_rules! views {
    () => { () };
    (_ $(, $($tail:tt)*)?) => {
        (_, $crate::views!($($($tail)*)?))
    };
    ($head:ident $(, $($tail:tt)*)?) => {
        ($head, $crate::views!($($($tail)*)?))
    };
}
