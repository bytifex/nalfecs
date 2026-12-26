use std::sync::Arc;

use bytifex_utils::containers::sbo_vec::SboVec;
use parking_lot::{RwLock, RwLockReadGuard};

use crate::{
    ComponentList, ObjectContainerIndex, TaskGuard, View, ViewDescriptor, WouldBlock,
    container::ContainerShared,
    object_container::ErasedObjects,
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

    /// `locked` gives the parts in the order of [`for_each_part`](Self::for_each_part).
    #[doc(hidden)]
    fn views<'s>(&'s self, locked: &mut LockedParts<'s, '_>) -> Self::Views<'s>;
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
    // Never inlined: `enter` is inlined into its caller, and this is the large part of it.
    #[inline(never)]
    fn lock_parts<'p>(
        &self,
        parts: impl Iterator<Item = &'p ViewDescriptorPart> + Clone,
        locked: &mut Locked<'a>,
    ) -> Result<(), WouldBlock> {
        for part in parts.clone() {
            locked
                .object_containers
                .push(self.lock(part.object_container_index)?);
        }

        // Only now that no lock can fail: a session that is not entered is not a visit.
        // Read with the locks held, so that it covers every change made before them.
        let latest = self.container.clock.latest();
        for part in parts {
            locked.last_visits.push(part.visit(latest));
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
        descriptors.for_each_part(&mut |part| locked.last_visits.push(part.visit(latest)));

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
    /// What the previous view of each part of the descriptors could see, in the order of
    /// the parts.
    pub(crate) last_visits: SboVec<Tick, 8>,
}

/// An object container that a session reads.
pub struct LockedObjectContainer<'a> {
    pub(crate) index: ObjectContainerIndex,
    pub(crate) objects: RwLockReadGuard<'a, dyn ErasedObjects>,
}

/// What the views of a session are put together from.
pub struct LockedParts<'s, 'x> {
    pub(crate) container: &'s ContainerShared,
    pub(crate) guard: &'s TaskGuard,
    /// The object containers that the session locked, in the order of their indices.
    pub(crate) object_containers: &'s [LockedObjectContainer<'s>],
    /// What each part's previous view could see, in the order of the parts.
    pub(crate) last_visits: &'x mut std::slice::Iter<'s, Tick>,
}

impl ViewDescriptors for () {
    type Views<'s> = ();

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

    fn views<'s>(&'s self, _locked: &mut LockedParts<'s, '_>) -> Self::Views<'s> {}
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
        locking.lock_parts_of_all(self, locked)
    }

    #[inline]
    fn views<'s>(&'s self, locked: &mut LockedParts<'s, '_>) -> Self::Views<'s> {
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
    fn views<'s>(&'s self, locked: &mut LockedParts<'s, '_>) -> Self::Views<'s> {
        View::new(self.parts.iter(), locked)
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
            .map(|part| part.object_container_index)
            .find(|index| *index >= from)
    }

    #[inline]
    fn for_each_part(&self, visit: &mut impl FnMut(&ViewDescriptorPart)) {
        self.parts().for_each(visit);
    }

    #[inline]
    fn lock<'a>(&self, locking: &Locking<'a>, locked: &mut Locked<'a>) -> Result<(), WouldBlock> {
        locking.lock_parts(self.parts(), locked)
    }

    #[inline]
    fn views<'s>(&'s self, locked: &mut LockedParts<'s, '_>) -> Self::Views<'s> {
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

/// A list of view descriptors for [`Container::enter`](crate::Container::enter), of any
/// length: `view_descriptors!(&bodies, &targets)`.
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
/// let session = container.enter(&mut guard, view_descriptors!(&positions, &healths));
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
/// Each name is bound to a reference to its view, so that no view is moved out of the list.
/// In `let views!(bodies, targets) = session.views();` the list lives until the end of the
/// block, and the session can't end before that. To end it earlier, keep the list in a
/// variable, and drop that first:
///
/// ```
/// # let session = ();
/// # let session_views = || (1, ("two", ()));
/// let all = session_views();
/// let nalfecs::views!(bodies, targets) = all;
/// # assert_eq!((bodies, targets), (&1, &"two"));
/// drop(all);
/// drop(session);
/// ```
#[macro_export]
macro_rules! views {
    () => { () };
    (_ $(, $($tail:tt)*)?) => {
        (_, $crate::views!($($($tail)*)?))
    };
    ($head:ident $(, $($tail:tt)*)?) => {
        (ref $head, $crate::views!($($($tail)*)?))
    };
}
