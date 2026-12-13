use std::{
    any::{Any, TypeId},
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use crate::{
    __private::{self, ComponentContainerGuard, LockMode, Token},
    ComponentAccess, ComponentIter, ComponentIterMut, ComponentView, ComponentViewDescriptor,
    Deferred, Object, ObjectContainer, ObjectContainerFor, ObjectContainerIndex,
    ObjectContainerView, ObjectIndex, WouldBlock,
    async_flush::FlushThread,
    component_view_descriptor_for_object_container::ComponentViewDescriptorForObjectContainer,
    lock_tracking::{ViewAcquisition, assert_can_block_on_locks},
    object_container_index::ContainerId,
};

/// # Adding and removing objects
///
/// Only inside a [`Container::deferred`] or [`Container::deferred_async`]
/// scope: the [`Deferred`] handle queues adds and removes, and they are
/// applied when the scope ends. There is no other way, so queued operations
/// cannot be forgotten.
///
/// # Locking
///
/// Views ([`Container::lock_view`], [`Container::component_iter`], ...) and
/// the end of a [`Container::deferred`] scope wait for the component locks
/// they need. Never do either while the same thread holds a view: that can
/// deadlock, so it panics instead (in every build). Queuing with [`Deferred`] and
/// [`Container::try_lock_view`] never wait.
///
/// Clones share the same objects.
#[derive(Clone)]
pub struct Container(Arc<Inner>);

struct Inner {
    id: ContainerId,
    object_containers: Vec<Box<dyn ObjectContainer>>,
    /// The component types of each object container, in field order.
    component_type_ids: Vec<Vec<TypeId>>,
    flush_thread: FlushThread,
}

impl Container {
    /// A container of the given object containers, one for each object type
    /// it stores.
    ///
    /// # Panics
    ///
    /// - If two containers have the same type: objects are added to the
    ///   container of their type, so a second one could never receive any.
    /// - If an object has two components of the same type, which is only
    ///   possible with a generic object, like `Pair<A, B> { a: A, b: B }` as
    ///   `Pair<u32, u32>`: a view could not tell them apart. (Non-generic
    ///   objects are checked when they are compiled.)
    #[track_caller]
    pub fn new(containers: impl IntoIterator<Item = Box<dyn ObjectContainer>>) -> Self {
        let object_containers: Vec<Box<dyn ObjectContainer>> = containers.into_iter().collect();
        let component_type_ids: Vec<Vec<TypeId>> = object_containers
            .iter()
            .map(|container| container.component_type_ids())
            .collect();

        for (container, type_ids) in object_containers.iter().zip(&component_type_ids) {
            for (position, type_id) in type_ids.iter().enumerate() {
                if type_ids[..position].contains(type_id) {
                    panic!(
                        "nalfecs: `{}` has two components of the same type",
                        container.type_name()
                    );
                }
            }
        }

        for (position, container) in object_containers.iter().enumerate() {
            let type_id = as_any(&**container).type_id();
            if object_containers[..position]
                .iter()
                .any(|earlier| as_any(&**earlier).type_id() == type_id)
            {
                panic!(
                    "nalfecs: `{}` was passed to `Container::new` more than once",
                    container.type_name()
                );
            }
        }

        Container(Arc::new(Inner {
            id: ContainerId::unique(),
            object_containers,
            component_type_ids,
            flush_thread: FlushThread::default(),
        }))
    }

    fn index(&self, position: usize) -> ObjectContainerIndex {
        ObjectContainerIndex {
            container_id: self.0.id,
            position,
        }
    }

    /// The object container storing `T` objects, if there is one.
    pub(crate) fn object_container_for<T>(&self) -> Option<(ObjectContainerIndex, &T::Container)>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        self.0
            .object_containers
            .iter()
            .enumerate()
            .find_map(|(position, container)| {
                let container = as_any(&**container).downcast_ref::<T::Container>()?;
                Some((self.index(position), container))
            })
    }

    /// The object container of the `T` object at `index`, if `index` was
    /// made by this container (or a clone of it) for a `T` object.
    pub(crate) fn object_container_of<T>(&self, index: ObjectIndex) -> Option<&T::Container>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let index = index.object_container_index;
        if index.container_id != self.0.id {
            return None;
        }
        as_any(&*self.0.object_containers[index.position]).downcast_ref::<T::Container>()
    }

    /// Describes a view of the components in `component_accesses`, in every
    /// object type that has all of them. Lock it with
    /// [`Container::lock_view`]; make it once and reuse it.
    ///
    /// # Panics
    ///
    /// If a component type is listed more than once, because locking it
    /// twice would deadlock.
    #[track_caller]
    pub fn view_descriptor(
        &self,
        component_accesses: &[ComponentAccess],
    ) -> ComponentViewDescriptor {
        for (position, access) in component_accesses.iter().enumerate() {
            if component_accesses[..position]
                .iter()
                .any(|earlier| earlier.type_id() == access.type_id())
            {
                panic!(
                    "component at index {position} is already part of the view; requesting a component type more than once would deadlock"
                );
            }
        }

        let view_descriptors = self
            .0
            .component_type_ids
            .iter()
            .enumerate()
            .filter_map(|(position, component_type_ids)| {
                let desc = ComponentViewDescriptorForObjectContainer::new(
                    component_type_ids,
                    component_accesses,
                )?;
                Some((self.index(position), desc))
            })
            .collect();

        ComponentViewDescriptor::new(self.0.id, view_descriptors, component_accesses.len())
    }

    #[track_caller]
    fn assert_own_view_descriptor(&self, view_desc: &ComponentViewDescriptor) {
        assert!(
            view_desc.container_id() == self.0.id,
            "nalfecs: the view descriptor was made by another `Container`"
        );
    }

    /// Locks the component containers of every object container matching
    /// `view_desc`, waiting for them if needed. The locks are held until the
    /// returned view is dropped.
    ///
    /// # Panics
    ///
    /// - If this thread already holds a view (see [`Container`]'s locking
    ///   notes).
    /// - If `view_desc` was made by another `Container`.
    #[track_caller]
    pub fn lock_view(&self, view_desc: &ComponentViewDescriptor) -> ComponentView<'_> {
        self.assert_own_view_descriptor(view_desc);
        let _acquisition = ViewAcquisition::start();

        let views = view_desc
            .view_descriptors
            .iter()
            .map(|(index, desc)| {
                self.lock_object_container(*index, desc, LockMode::Wait)
                    .expect("waiting for locks always gets them")
            })
            .collect();
        ComponentView::new(views, view_desc.number_of_components())
    }

    /// Like [`Container::lock_view`], but fails instead of waiting if a lock
    /// is held by someone else. Can be called while holding another view.
    ///
    /// # Panics
    ///
    /// If `view_desc` was made by another `Container`.
    #[track_caller]
    pub fn try_lock_view(
        &self,
        view_desc: &ComponentViewDescriptor,
    ) -> Result<ComponentView<'_>, WouldBlock> {
        self.assert_own_view_descriptor(view_desc);

        let views = view_desc
            .view_descriptors
            .iter()
            .map(|(index, desc)| {
                self.lock_object_container(*index, desc, LockMode::Try)
                    .ok_or(WouldBlock)
            })
            .collect::<Result<_, _>>()?;
        Ok(ComponentView::new(views, view_desc.number_of_components()))
    }

    /// Like [`Container::lock_view`], but only locks the object container
    /// that `object_index` belongs to. The view is empty if `object_index`
    /// was made by another `Container`.
    ///
    /// # Panics
    ///
    /// Like [`Container::lock_view`].
    #[track_caller]
    pub fn lock_view_for_object(
        &self,
        view_desc: &ComponentViewDescriptor,
        object_index: ObjectIndex,
    ) -> ComponentView<'_> {
        self.assert_own_view_descriptor(view_desc);
        let _acquisition = ViewAcquisition::start();

        let views = view_desc
            .view_descriptors
            .iter()
            .filter(|(index, _)| *index == object_index.object_container_index)
            .map(|(index, desc)| {
                self.lock_object_container(*index, desc, LockMode::Wait)
                    .expect("waiting for locks always gets them")
            })
            .collect();
        ComponentView::new(views, view_desc.number_of_components())
    }

    /// Locks the part of a view in one object container. `None` only if
    /// `mode` is [`LockMode::Try`] and a lock is held.
    fn lock_object_container(
        &self,
        index: ObjectContainerIndex,
        desc: &ComponentViewDescriptorForObjectContainer,
        mode: LockMode,
    ) -> Option<ObjectContainerView<'_>> {
        let container = &*self.0.object_containers[index.position];
        let token = &Token::new();

        // Shared, so views do not block each other; held by the view, so the
        // objects stay where they are.
        let objects = __private::read(container.objects(token), mode)?;

        // Every view locks the components in the same order (ascending id),
        // so views waiting for each other cannot deadlock.
        let accesses = desc.component_container_accesses();
        let mut guards: Vec<Option<ComponentContainerGuard>> =
            accesses.iter().map(|_| None).collect();
        for &position in desc.lock_order() {
            let (id, access) = accesses[position];
            guards[position] = Some(container.lock_component(token, id, access, mode)?);
        }

        let guards = guards
            .into_iter()
            .map(|guard| guard.expect("every component is locked"));
        Some(ObjectContainerView::new(index, objects, guards.collect()))
    }

    /// Calls `f` with an iterator over every `T` component. The components are
    /// locked for reading while `f` runs.
    ///
    /// # Panics
    ///
    /// If this thread already holds a view, like [`Container::lock_view`].
    #[track_caller]
    pub fn component_iter<T: 'static, R>(&self, f: impl FnOnce(ComponentIter<'_, T>) -> R) -> R {
        let view_desc = self.view_descriptor(&[ComponentAccess::immutable::<T>()]);
        let mut view = self.lock_view(&view_desc);
        let slices: Vec<&[T]> = view
            .object_container_views_mut()
            .map(|view| view.split().next_immutable::<T>().as_slice())
            .collect();
        f(slices.into_iter().flatten())
    }

    /// Calls `f` with an iterator over every `T` component. The components are
    /// locked for writing while `f` runs.
    ///
    /// # Panics
    ///
    /// If this thread already holds a view, like [`Container::lock_view`].
    #[track_caller]
    pub fn component_iter_mut<T: 'static, R>(
        &self,
        f: impl FnOnce(ComponentIterMut<'_, T>) -> R,
    ) -> R {
        let view_desc = self.view_descriptor(&[ComponentAccess::mutable::<T>()]);
        let mut view = self.lock_view(&view_desc);
        let slices: Vec<&mut [T]> = view
            .object_container_views_mut()
            .map(|view| view.split().next_mutable::<T>().as_mut_slice())
            .collect();
        f(slices.into_iter().flatten())
    }

    /// Runs `f` with a [`Deferred`] handle for adding and removing objects,
    /// then applies everything queued, waiting for the component locks.
    /// Returns what `f` returns.
    ///
    /// Views must be dropped before the scope ends, so lock them inside `f`:
    ///
    /// ```
    /// # pub struct Pos(pub f32);
    /// # pub struct Vel(pub f32);
    /// # #[nalfecs::object(container_name = "BallContainer")]
    /// # pub struct Ball { pos: Pos, vel: Vel }
    /// # let container = nalfecs::Container::new([
    /// #     Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
    /// # ]);
    /// use nalfecs::ComponentAccess;
    ///
    /// container.deferred(|deferred| {
    ///     let _ = deferred.add(Ball { pos: Pos(-1.0), vel: Vel(0.0) });
    ///     let _ = deferred.add(Ball { pos: Pos(1.0), vel: Vel(0.0) });
    /// });
    ///
    /// let view_desc = container.view_descriptor(&[
    ///     ComponentAccess::immutable::<Pos>(),
    ///     ComponentAccess::mutable::<Vel>(),
    /// ]);
    /// container.deferred(|deferred| {
    ///     let mut view = container.lock_view(&view_desc);
    ///     for (index, pos, vel) in nalfecs::container_iter!(<Pos, mut Vel>, &mut view) {
    ///         vel.0 += 1.0;
    ///         if pos.0 < 0.0 {
    ///             deferred.remove::<Ball>(index);
    ///         }
    ///     }
    /// }); // the removal is applied here
    /// # assert_eq!(container.component_iter::<Pos, _>(|iter| iter.count()), 1);
    /// ```
    ///
    /// The end of the scope applies every queued operation of the container,
    /// including those queued by other threads' scopes that are still
    /// running. Scopes can be nested; the inner one applies what is queued so
    /// far. If `f` panics, its operations stay queued and are applied when the
    /// next scope ends.
    ///
    /// The operations are applied one object type at a time. A view sees all
    /// of a scope's changes to an object type or none of them, but a view
    /// spanning several object types can see the changes to one type before
    /// those to another (for example an object replaced by an object of
    /// another type briefly appearing twice, or not at all).
    ///
    /// # Panics
    ///
    /// - If this thread still holds a view when the scope ends.
    /// - If the destructor of a removed component panics. The operations of
    ///   the other object types are still applied first.
    #[track_caller]
    pub fn deferred<R>(&self, f: impl FnOnce(&Deferred<'_>) -> R) -> R {
        let result = f(&Deferred::new(self));
        self.end_scope();
        result
    }

    /// Like [`Container::deferred`], for async code. Applying the queued
    /// operations never blocks the executor. If the locks are free, they are
    /// applied right away. If someone else holds them, the task yields once
    /// and tries again; if they are still busy, a helper thread waits for the
    /// locks and applies the operations while the task sleeps. So a contended
    /// scope neither keeps a core busy nor can be starved by views that keep
    /// overlapping: the helper waits in line like [`Container::deferred`].
    /// The helper thread only runs while there is such a scope.
    ///
    /// ```
    /// # use nalfecs::{Container, ObjectContainer};
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object(container_name = "BallContainer")]
    /// # pub struct Ball { position: Position }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
    ///
    /// // Tasks on any thread can add (and remove) objects at the same time.
    /// let tasks: Vec<_> = (0..4)
    ///     .map(|task| {
    ///         let container = container.clone();
    ///         tokio::spawn(async move {
    ///             container
    ///                 .deferred_async(async |deferred| {
    ///                     let _ = deferred.add(Ball { position: Position(task as f32) });
    ///                     // Other async work can be awaited inside the scope.
    ///                     tokio::task::yield_now().await;
    ///                 })
    ///                 .await;
    ///         })
    ///     })
    ///     .collect();
    /// for task in tasks {
    ///     task.await.unwrap();
    /// }
    ///
    /// assert_eq!(container.component_iter::<Position, _>(|positions| positions.count()), 4);
    /// # });
    /// ```
    ///
    /// A view's locks cannot move between threads, so a task that can (like
    /// one from `tokio::spawn`) cannot hold a view across an `await`: lock
    /// views between `await`s.
    ///
    /// If the returned future is dropped before it completes (for example a
    /// cancelled task), its operations stay queued and are applied when the
    /// next scope ends, or by the helper thread if it was already asked to.
    ///
    /// # Panics
    ///
    /// - If applying the operations is blocked while this thread holds a
    ///   view, which could make it wait forever. For example a view held
    ///   across the end of the scope on a single-threaded runtime. The check
    ///   cannot tell which task holds the view: it also panics when another
    ///   task on this thread holds one (even of other components) while
    ///   someone else blocks the operations, although that other task would
    ///   release it eventually.
    /// - If the destructor of a removed component panics. The operations of
    ///   the other object types are still applied first.
    pub async fn deferred_async<R>(&self, f: impl AsyncFnOnce(&Deferred<'_>) -> R) -> R {
        let result = f(&Deferred::new(self)).await;
        self.end_async_scope().await;
        result
    }

    #[track_caller]
    fn end_scope(&self) {
        assert_can_block_on_locks("ending a `Container::deferred` scope");
        self.apply_pending();
    }

    async fn end_async_scope(&self) {
        if self.try_apply_pending() {
            return;
        }

        // On a single-threaded runtime a view held by this thread may never
        // be released while this task waits.
        assert_can_block_on_locks("ending a `Container::deferred_async` scope");

        // Short contention is common: let the lock holders run once.
        YieldNow::default().await;
        if self.try_apply_pending() {
            return;
        }

        self.0.flush_thread.flush(self).await;
    }

    /// Applies every queued operation, waiting for the locks.
    pub(crate) fn apply_pending(&self) {
        let token = &Token::new();
        self.for_each_object_container(|object_container| {
            object_container
                .apply_pending(token, LockMode::Wait)
                .expect("waiting for locks always gets them");
        });
    }

    /// Applies what it can without waiting. Returns whether everything was
    /// applied.
    fn try_apply_pending(&self) -> bool {
        let token = &Token::new();
        let mut applied_everything = true;
        self.for_each_object_container(|object_container| {
            if object_container
                .apply_pending(token, LockMode::Try)
                .is_err()
            {
                applied_everything = false;
            }
        });
        applied_everything
    }

    /// Runs `f` for every object container, even if it panics for one (when
    /// the destructor of a removed component panics): the first panic is
    /// resumed once all of them are done, so the other object types' queued
    /// operations are still applied.
    fn for_each_object_container(&self, mut f: impl FnMut(&dyn ObjectContainer)) {
        let mut first_panic = None;
        for object_container in &self.0.object_containers {
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| f(&**object_container))) {
                first_panic.get_or_insert(panic);
            }
        }
        if let Some(panic) = first_panic {
            resume_unwind(panic);
        }
    }

    pub(crate) fn flush_thread(&self) -> &FlushThread {
        &self.0.flush_thread
    }
}

fn as_any(container: &dyn ObjectContainer) -> &dyn Any {
    container
}

/// Lets the executor run other tasks once, without depending on a specific
/// runtime.
#[derive(Default)]
struct YieldNow {
    yielded: bool,
}

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.yielded {
            return Poll::Ready(());
        }
        self.yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}
