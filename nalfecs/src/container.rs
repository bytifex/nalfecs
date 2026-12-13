use std::{
    any::TypeId,
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use crate::{
    __private::Token,
    ComponentAccess, ComponentIter, ComponentIterMut, ComponentView, ComponentViewDescriptor,
    ComponentViewIterator, Deferred, GenerationalSlotMap, Object, ObjectContainer,
    ObjectContainerFor, ObjectContainerIndex, ObjectIndex, WouldBlock,
    async_flush::AsyncFlusher,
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
#[derive(Clone)]
pub struct Container {
    id: ContainerId,
    object_containers: Arc<GenerationalSlotMap<Box<dyn ObjectContainer>>>,
    object_container_indices_by_type: Arc<HashMap<TypeId, ObjectContainerIndex>>,
    async_flusher: Arc<AsyncFlusher>,
}

impl Container {
    /// # Panics
    ///
    /// If two containers have the same type: objects are added to the
    /// container of their type, so a second one could never receive any.
    #[track_caller]
    pub fn new(containers: impl IntoIterator<Item = Box<dyn ObjectContainer>>) -> Self {
        let id = ContainerId::unique();
        let mut object_containers = GenerationalSlotMap::default();
        let mut object_container_indices_by_type = HashMap::new();

        for container in containers {
            let object_container_type = container.as_any().type_id();
            let type_name = container.type_name();
            let object_container_index = ObjectContainerIndex {
                container_id: id,
                slot: object_containers.create_object(container),
            };

            if object_container_indices_by_type
                .insert(object_container_type, object_container_index)
                .is_some()
            {
                panic!("nalfecs: `{type_name}` was passed to `Container::new` more than once");
            }
        }

        Container {
            id,
            object_containers: Arc::new(object_containers),
            object_container_indices_by_type: Arc::new(object_container_indices_by_type),
            async_flusher: Arc::default(),
        }
    }

    pub fn get_object_container_for<T>(&self) -> Option<&T::Container>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        self.typed_object_container::<T>()
            .map(|(_index, container)| container)
    }

    pub(crate) fn typed_object_container<T>(&self) -> Option<(ObjectContainerIndex, &T::Container)>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let object_container_index = *self
            .object_container_indices_by_type
            .get(&TypeId::of::<T::Container>())?;
        let container = self.object_container(object_container_index)?;
        let typed_container = container.as_any().downcast_ref::<T::Container>()?;
        Some((object_container_index, typed_container))
    }

    pub(crate) fn typed_object_container_of<T>(&self, index: ObjectIndex) -> Option<&T::Container>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let container = self.object_container(index.object_container_index)?;
        container.as_any().downcast_ref::<T::Container>()
    }

    /// # Panics
    ///
    /// Panics if a component type is listed more than once, because locking
    /// it twice would deadlock.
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
            .object_containers
            .iter()
            .filter_map(|(index, container)| {
                Some((
                    ObjectContainerIndex {
                        container_id: self.id,
                        slot: index,
                    },
                    container.view_descriptor(&Token::new(), component_accesses)?,
                ))
            })
            .collect();

        ComponentViewDescriptor::new(self.id, view_descriptors, component_accesses.len())
    }

    /// The object container at `index`, if `index` was made by this
    /// container (or a clone of it).
    fn object_container(&self, index: ObjectContainerIndex) -> Option<&dyn ObjectContainer> {
        if index.container_id != self.id {
            return None;
        }
        self.object_containers
            .get_ref(index.slot)
            .map(|container| &**container)
    }

    #[track_caller]
    fn assert_own_view_descriptor(&self, view_desc: &ComponentViewDescriptor) {
        assert!(
            view_desc.container_id() == self.id,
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

        let object_container_views = view_desc
            .view_descriptors
            .iter()
            .filter_map(|(container_index, view_desc_for_container)| {
                let container = self.object_container(*container_index)?;
                container
                    .iter_views_for(&Token::new(), view_desc_for_container)
                    .map(|view| view.with_object_container_index(*container_index))
            })
            .collect();

        ComponentView::new(object_container_views, view_desc.number_of_components())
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
        let mut object_container_views = Vec::with_capacity(view_desc.view_descriptors.len());

        for (container_index, view_desc_for_container) in &view_desc.view_descriptors {
            let Some(container) = self.object_container(*container_index) else {
                continue;
            };
            if let Some(view) =
                container.try_iter_views_for(&Token::new(), view_desc_for_container)?
            {
                object_container_views.push(view.with_object_container_index(*container_index));
            }
        }

        Ok(ComponentView::new(
            object_container_views,
            view_desc.number_of_components(),
        ))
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

        ComponentView::new(
            self.view_for_object(view_desc, object_index)
                .into_iter()
                .collect(),
            view_desc.number_of_components(),
        )
    }

    fn view_for_object<'a>(
        &'a self,
        view_desc: &ComponentViewDescriptor,
        object_index: ObjectIndex,
    ) -> Option<ComponentViewIterator<'a>> {
        let (container_index, view_desc_for_container) = view_desc
            .view_descriptors
            .iter()
            .find(|(container_index, _)| *container_index == object_index.object_container_index)?;
        let container = self.object_container(*container_index)?;
        container
            .iter_views_for(&Token::new(), view_desc_for_container)
            .map(|view| view.with_object_container_index(*container_index))
    }

    /// Calls `f` with an iterator over every `T` component. The components are
    /// locked for reading while `f` runs.
    #[track_caller]
    pub fn component_iter<T: 'static, R>(&self, f: impl FnOnce(ComponentIter<'_, T>) -> R) -> R {
        let view_desc = self.view_descriptor(&[ComponentAccess::immutable::<T>()]);
        let mut view = self.lock_view(&view_desc);
        let slices = view
            .object_container_views_mut()
            .map(|object_container_view| {
                object_container_view
                    .split()
                    .next_immutable::<T>()
                    .as_slice()
            })
            .collect();
        f(ComponentIter::new(slices))
    }

    /// Calls `f` with an iterator over every `T` component. The components are
    /// locked for writing while `f` runs.
    #[track_caller]
    pub fn component_iter_mut<T: 'static, R>(
        &self,
        f: impl FnOnce(ComponentIterMut<'_, T>) -> R,
    ) -> R {
        let view_desc = self.view_descriptor(&[ComponentAccess::mutable::<T>()]);
        let mut view = self.lock_view(&view_desc);
        let slices = view
            .object_container_views_mut()
            .map(|object_container_view| {
                object_container_view
                    .split()
                    .next_mutable::<T>()
                    .as_mut_slice()
            })
            .collect();
        f(ComponentIterMut::new(slices))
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
    /// # Panics
    ///
    /// If this thread still holds a view when the scope ends.
    #[track_caller]
    pub fn deferred<R>(&self, f: impl FnOnce(&Deferred<'_>) -> R) -> R {
        let result = f(&Deferred::new(self));
        self.flush();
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
    /// If the returned future is dropped before it completes (for example a
    /// cancelled task), its operations stay queued and are applied when the
    /// next scope ends, or by the helper thread if it was already asked to.
    ///
    /// # Panics
    ///
    /// - If applying the operations is blocked while this thread holds a
    ///   view, which could make it wait forever. For example a view held
    ///   across the end of the scope on a single-threaded runtime.
    /// - If the destructor of a removed component panics.
    pub async fn deferred_async<R>(&self, f: impl AsyncFnOnce(&Deferred<'_>) -> R) -> R {
        let result = f(&Deferred::new(self)).await;
        self.flush_without_blocking().await;
        result
    }

    #[track_caller]
    fn flush(&self) {
        assert_can_block_on_locks("ending a `Container::deferred` scope");
        self.apply_pending_blocking();
    }

    /// Applies every queued operation, waiting for the locks.
    pub(crate) fn apply_pending_blocking(&self) {
        let token = &Token::new();
        for (_index, object_container) in self.object_containers.iter() {
            if object_container.has_pending(token) {
                object_container.flush(token);
            }
        }
    }

    /// Applies what it can without waiting. Returns whether everything was
    /// applied.
    fn try_apply_pending(&self) -> bool {
        let token = &Token::new();
        let mut applied_everything = true;
        for (_index, object_container) in self.object_containers.iter() {
            if object_container.has_pending(token) && object_container.try_flush(token).is_err() {
                applied_everything = false;
            }
        }
        applied_everything
    }

    pub(crate) fn async_flusher(&self) -> &AsyncFlusher {
        &self.async_flusher
    }

    async fn flush_without_blocking(&self) {
        if self.try_apply_pending() {
            return;
        }

        // Blocked while this thread holds a view: on a single-threaded
        // runtime that view may never be released while this task waits.
        assert_can_block_on_locks("ending a `Container::deferred_async` scope");

        // Short contention is common; let the lock holders run once.
        YieldNow(false).await;
        if self.try_apply_pending() {
            return;
        }

        self.async_flusher.request(self).await;
    }
}

/// Lets the executor run other tasks once, without depending on a specific
/// runtime.
struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}
