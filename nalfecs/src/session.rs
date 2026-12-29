use crate::{
    ComponentList, Container, Object, ObjectIndex, TaskGuard, UnknownObjectType, ViewDescriptor,
    ViewDescriptors, apply_scope,
    pending::RemoveObject,
    view::WhenLocked,
    view_descriptors::{Locked, LockedParts, Locking},
};

/// One period in which a task reads a [`Container`], through the views of the view descriptors
/// it was entered with.
///
/// [`Container::enter_blocking`] starts it, and is given everything that the session reads: one
/// view descriptor, or a list of them. The session borrows its [`TaskGuard`] until it is dropped.
///
/// - **Locks:** the session locks every object type that its descriptors cover for reading
///   when it starts, each of them once, and keeps the locks until it ends. A view cannot be
///   added to it later.
/// - **Views** come from [`views`](Self::views). They borrow the session, so they end first.
/// - **Queued operations** wait in the guard. When the session ends they go to the queue of
///   the container, in the order they were queued, and the queue is applied as far as that
///   needs no waiting.
///
/// A call of another task that writes at once, e.g. [`Container::add_blocking`], waits for the
/// sessions that read the object types it writes, so a session should end when its reading does.
///
/// A session can be shared by threads and sent to another one, and so can its views. The
/// threads that queue through one session wait for each other while they queue; a session per
/// thread avoids that.
///
/// # Leaking
///
/// A session ends when it is dropped. One that never is, e.g. after [`std::mem::forget`],
/// keeps its object types locked for reading for good, and nothing reports that: a call that
/// waits to write one of them waits forever, and so does every session that then waits behind
/// that call. What the session queued is not lost: its guard keeps it.
///
/// ```
/// # use nalfecs::{Container, TaskGuard, component_types, components, view_descriptors, views};
/// # pub struct Position(pub f32);
/// # pub struct Health(pub u32);
/// # #[nalfecs::object]
/// # pub struct Ship { position: Position, health: Health }
/// # let container = Container::builder().with_container_of::<Ship>().build();
/// # let mut guard = TaskGuard::new();
/// # container.add_blocking(&mut guard, Ship { position: Position(1.0), health: Health(0) }).unwrap();
/// let position_descriptor = container.view_descriptor(component_types!(Position));
/// let health_descriptor = container.view_descriptor(component_types!(Health));
///
/// {
///     let session = container.enter_blocking(
///         &mut guard,
///         view_descriptors!(&position_descriptor, &health_descriptor),
///     );
///     let views!(positions, healths) = session.views();
///     healths.for_each(|index, components!(health)| {
///         if health.0 == 0 && positions.get(index).is_some() {
///             session.remove_later(index);
///         }
///     });
/// }
/// // The session has ended, and the ship is gone.
/// assert!(container.enter_blocking(&mut guard, &health_descriptor).views().is_empty());
/// ```
pub struct Session<'a, D> {
    core: SessionCore<'a>,
    descriptors: D,
}

/// What a session has that does not depend on the type of its descriptors.
pub(crate) struct SessionCore<'a> {
    pub(crate) container: &'a Container,
    pub(crate) guard: &'a mut TaskGuard,
    pub(crate) locked: Locked<'a>,
}

impl<'a, D: ViewDescriptors> Session<'a, D> {
    /// Makes `container` ready for a session of `guard` to lock what `descriptors` cover:
    /// hands what the guard has queued over to it, and applies its queued operations as far
    /// as that needs no waiting.
    ///
    /// # Panics
    ///
    /// If the current thread is applying queued operations, or if a descriptor was created by
    /// another container.
    #[inline(always)]
    #[track_caller]
    pub(crate) fn prepare(
        container: &'a Container,
        guard: &mut TaskGuard,
        descriptors: &D,
        when_locked: WhenLocked,
    ) -> Locking<'a> {
        apply_scope::assert_not_applying(
            "a session can't be entered",
            "e.g. in the `Drop` of a removed component",
        );

        let shared = container.shared();
        let locking = Locking {
            container: shared,
            when_locked,
        };
        assert!(
            descriptors.are_created_by(&locking),
            "the view descriptor was created by another container"
        );

        if let Some(operations) = guard.queued_for(&shared.pending) {
            shared
                .pending
                .apply_or_take_over(operations, &shared.object_containers, &shared.clock);
        }
        shared
            .pending
            .try_apply(&shared.object_containers, &shared.clock);

        locking
    }

    /// A session of `guard` in `container` that has locked `locked` for `descriptors`.
    #[inline(always)]
    pub(crate) fn new(
        container: &'a Container,
        guard: &'a mut TaskGuard,
        descriptors: D,
        locked: Locked<'a>,
    ) -> Self {
        Self {
            core: SessionCore {
                container,
                guard,
                locked,
            },
            descriptors,
        }
    }

    /// The view of the session's descriptor, or the views of its list of descriptors as a
    /// list in the same order, which the pattern [`views!`](crate::views) takes apart.
    ///
    /// The views borrow the session. A view is a few references into it: taking one locks
    /// nothing and looks nothing up.
    #[inline]
    pub fn views(&self) -> D::Views<'_> {
        self.descriptors.views(&mut LockedParts {
            session: &self.core,
            parts: &self.core.locked.parts,
        })
    }
}

impl<D> Session<'_, D> {
    /// Queues `object` to be stored, like [`Container::add_later`].
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    pub fn add_later<T: Object + Send>(&self, object: T) -> Result<(), UnknownObjectType<T>> {
        let operation = self.core.container.add_object(object)?;
        self.core
            .guard
            .buffer(&self.core.container.shared().pending, operation);
        Ok(())
    }

    /// Queues the removal of an object, like [`Container::remove_later`].
    pub fn remove_later(&self, index: impl Into<ObjectIndex>) {
        let index = index.into();
        self.core.guard.buffer(
            &self.core.container.shared().pending,
            RemoveObject { index },
        );
    }

    /// Queues `update` for every object that `descriptor` covers, like
    /// [`Container::bulk_update_later`].
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container, or if its list names a component type
    /// twice.
    #[track_caller]
    pub fn bulk_update_later<L, F>(&self, descriptor: &ViewDescriptor<L>, update: F)
    where
        L: ComponentList,
        F: for<'m> FnMut(ObjectIndex, L::Muts<'m>) + Send + 'static,
    {
        if let Some(operation) = self.core.container.bulk_update(descriptor, update) {
            self.core
                .guard
                .buffer(&self.core.container.shared().pending, operation);
        }
    }
}

impl<D> Drop for Session<'_, D> {
    fn drop(&mut self) {
        // Released first, so that what was queued can be applied to what the session read.
        self.core.locked.object_containers.clear();

        let shared = self.core.container.shared();
        // An operation that panics during a panic would abort the program.
        let applies = !std::thread::panicking();
        self.core.guard.end_session(&shared.pending, |operations| {
            if applies {
                shared.pending.apply_or_take_over(
                    operations,
                    &shared.object_containers,
                    &shared.clock,
                );
            } else {
                shared.pending.take_over(operations);
            }
        });

        // What is queued now: what was just moved to the queue, or what other threads queued.
        if applies {
            shared
                .pending
                .try_apply(&shared.object_containers, &shared.clock);
        }
    }
}
