use crate::{
    ComponentList, Container, ContainerGuard, Covers, Object, ObjectIndex, ObjectTypeNotStored,
    TryViewOnError, UnknownObjectType, View, ViewDescriptor, WouldBlock, apply_scope,
    pending::RemoveObject, view::WhenLocked,
};

/// One period in which a task reads a [`Container`]: every [`View`] is taken from a session.
///
/// [`Container::enter`] starts it. It borrows its [`ContainerGuard`] until it is dropped, and
/// its views borrow it, so they end first.
///
/// - **Views** take their read locks and nothing else. Any number of them can exist at once.
/// - **Queued operations** wait in the guard. When the session ends they go to the queue of
///   the container, in the order they were queued, and the queue is applied as far as that
///   needs no waiting.
///
/// A session that goes on taking views keeps a waiting [`Container::try_add`] or
/// [`Container::apply_pending`] of other tasks out, so it should end when its views do.
///
/// A session can be shared by threads and sent to another one, and so can its views. The
/// threads that queue through one session wait for each other while they queue; a session per
/// thread avoids that.
///
/// ```
/// # use nalfecs::{Container, ContainerGuard, component_types, components};
/// # pub struct Position(pub f32);
/// # pub struct Health(pub u32);
/// # #[nalfecs::object]
/// # pub struct Ship { position: Position, health: Health }
/// # let container = Container::builder().with_container_of::<Ship>().build();
/// # let mut guard = ContainerGuard::new();
/// # container.try_add(&mut guard, Ship { position: Position(1.0), health: Health(0) }).unwrap();
/// # let positions = container.view_descriptor(component_types!(Position));
/// # let healths = container.view_descriptor(component_types!(Health));
/// let session = container.enter(&mut guard);
/// let positions = session.view(&positions);
/// let healths = session.view(&healths);
/// healths.for_each(|index, components!(health)| {
///     if health.0 == 0 && positions.get(index).is_some() {
///         session.remove_later(index);
///     }
/// });
/// # drop((positions, healths));
/// # drop(session);
/// # assert!(container.enter(&mut guard).view(&container.view_descriptor(component_types!(Health))).is_empty());
/// ```
pub struct Session<'a> {
    container: &'a Container,
    guard: &'a mut ContainerGuard,
}

impl<'a> Session<'a> {
    /// Starts a session of `guard` in `container`: applies the container's queued operations
    /// as far as that needs no waiting, and passes its gate.
    ///
    /// Fails only with [`WhenLocked::GiveUp`].
    ///
    /// # Panics
    ///
    /// If the current thread is applying queued operations.
    #[track_caller]
    pub(crate) fn enter(
        container: &'a Container,
        guard: &'a mut ContainerGuard,
        when_locked: WhenLocked,
    ) -> Result<Self, WouldBlock> {
        apply_scope::assert_not_applying(
            "a session can't be entered",
            "e.g. in the `Drop` of a removed component",
        );

        let shared = container.shared();
        shared
            .pending
            .try_apply(&shared.object_containers, &shared.clock);
        shared.gate.pass(when_locked)?;

        Ok(Self { container, guard })
    }

    /// Locks the components of `descriptor` for reading, and waits for the locks if it has to.
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container.
    #[track_caller]
    pub fn view<'s, L: ComponentList>(&'s self, descriptor: &'s ViewDescriptor<L>) -> View<'s, L> {
        match self
            .container
            .lock_view(self.guard, descriptor, WhenLocked::Wait)
        {
            Ok(view) => view,
            Err(WouldBlock) => unreachable!("waiting for a lock doesn't fail"),
        }
    }

    /// Like [`view`](Self::view), but fails instead of waiting for a lock.
    #[track_caller]
    pub fn try_view<'s, L: ComponentList>(
        &'s self,
        descriptor: &'s ViewDescriptor<L>,
    ) -> Result<View<'s, L>, WouldBlock> {
        self.container
            .lock_view(self.guard, descriptor, WhenLocked::GiveUp)
    }

    /// Like [`view`](Self::view), but only of the objects of type `T`.
    ///
    /// It compiles only if `T` has every component that the list requires. It fails if the
    /// container wasn't built to store objects of type `T`.
    ///
    /// # Panics
    ///
    /// If `descriptor` was created by another container.
    #[track_caller]
    pub fn view_on<'s, T: Object, L: Covers<T>>(
        &'s self,
        descriptor: &'s ViewDescriptor<L>,
    ) -> Result<View<'s, L>, ObjectTypeNotStored> {
        match self
            .container
            .lock_view_on::<T, L>(self.guard, descriptor, WhenLocked::Wait)
        {
            Ok(view) => Ok(view),
            Err(TryViewOnError::ObjectTypeNotStored(error)) => Err(error),
            Err(TryViewOnError::WouldBlock) => unreachable!("waiting for a lock doesn't fail"),
        }
    }

    /// Like [`view_on`](Self::view_on), but also fails instead of waiting for a lock.
    #[track_caller]
    pub fn try_view_on<'s, T: Object, L: Covers<T>>(
        &'s self,
        descriptor: &'s ViewDescriptor<L>,
    ) -> Result<View<'s, L>, TryViewOnError> {
        self.container
            .lock_view_on::<T, L>(self.guard, descriptor, WhenLocked::GiveUp)
    }

    /// Queues `object` to be stored, like [`Container::try_add_later`].
    ///
    /// It fails if the container wasn't built to store objects of type `T`.
    pub fn try_add_later<T: Object + Send>(&self, object: T) -> Result<(), UnknownObjectType<T>> {
        let operation = self.container.add_object(object)?;
        self.guard
            .buffer(&self.container.shared().pending, operation);
        Ok(())
    }

    /// Queues the removal of an object, like [`Container::remove_later`].
    pub fn remove_later(&self, index: ObjectIndex) {
        self.guard
            .buffer(&self.container.shared().pending, RemoveObject { index });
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
        if let Some(operation) = self.container.bulk_update(descriptor, update) {
            self.guard
                .buffer(&self.container.shared().pending, operation);
        }
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        let shared = self.container.shared();
        self.guard.end_session(&shared.pending);

        // An operation that panics during a panic would abort the program.
        if !std::thread::panicking() {
            shared
                .pending
                .try_apply(&shared.object_containers, &shared.clock);
        }
    }
}
