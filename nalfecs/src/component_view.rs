use std::marker::PhantomData;

use crate::{
    __private::ChangeTicks,
    ChangeTick, Container, ObjectContainerIndex, ObjectContainerView,
    change_tick::ViewTick,
    component_list::AccessListTail,
    deadlock::HoldingGuard,
    inline_vec::InlineVec,
    lock_async::{NotifyOnDrop, Waiters},
};

/// The parts of a view, one per object type it covers. The first is kept
/// inline, so that locking a view of one object type (and always a view for
/// one object) allocates nothing; more inline parts measured slower, as the
/// view gets larger to move.
pub(crate) type Parts<'a, L> = InlineVec<ObjectContainerView<'a, L>, 1>;

/// Holds the component container locks of every object container matching a
/// [`ComponentViewDescriptor`](crate::ComponentViewDescriptor). `L` is its
/// component list (see [`ComponentList`](crate::ComponentList)).
///
/// Created by [`Container::lock_view`](crate::Container::lock_view). The locks
/// are released when this value is dropped, and every reference obtained
/// through it borrows from it, so references can never outlive the locks.
pub struct ComponentView<'a, L: AccessListTail> {
    /// The record of its locks in the deadlock detection's graph, if a task
    /// locked it. First, so that it is forgotten before the locks are
    /// released: a released lock is never taken for held.
    holding: Option<HoldingGuard<'a>>,
    /// Applies the operations it committed, once it is dropped.
    container: &'a Container,
    object_container_views: Parts<'a, L>,
    number_of_components: usize,
    change_tick: ViewTick<'a>,
    since: ChangeTick,
    _list: PhantomData<fn() -> L>,
    /// Wakes the tasks waiting in `Container::lock_view_async`. Last, so
    /// that it is dropped after the lock guards of `object_container_views`.
    _notify: NotifyOnDrop<'a>,
}

impl<L: AccessListTail> std::fmt::Debug for ComponentView<'_, L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComponentView")
            .field("components", &std::any::type_name::<L>())
            .field("object_types", &self.object_container_views.len())
            .field("len", &self.len())
            .field("since", &self.since)
            .finish_non_exhaustive()
    }
}

impl<'a, L: AccessListTail> ComponentView<'a, L> {
    /// `change_tick` is the tick taken when the view was locked, if it
    /// writes a tracked component; otherwise it is taken when asked for.
    pub(crate) fn new(
        mut object_container_views: Parts<'a, L>,
        number_of_components: usize,
        change_tick: Option<ChangeTick>,
        change_ticks: &'a ChangeTicks,
        waiters: &'a Waiters,
        holding: Option<HoldingGuard<'a>>,
        container: &'a Container,
    ) -> Self {
        for view in object_container_views.iter_mut() {
            view.set_change_tick(change_tick);
        }
        let change_tick = ViewTick::new(change_tick, change_ticks);
        Self {
            holding,
            container,
            object_container_views,
            number_of_components,
            change_tick,
            since: ChangeTick::START,
            _list: PhantomData,
            _notify: NotifyOnDrop(waiters),
        }
    }

    /// A point during this view, while it holds its locks: changes made
    /// through it are recorded with this tick. Keep it, and pass it to
    /// [`ComponentView::with_since`] next time to see only the changes made
    /// after this view.
    ///
    /// A view that writes a tracked component takes it when it is locked;
    /// any other view only when this is first called, which saves the
    /// counter for views that never ask. So for such a view, this and each
    /// [`ObjectContainerView::change_tick`](crate::ObjectContainerView::change_tick)
    /// can be different ticks; each of them is a valid starting point.
    pub fn change_tick(&self) -> ChangeTick {
        self.change_tick.get()
    }

    /// Makes the `changed` components of the macros (like `changed A` in
    /// [`container_iter!`](crate::container_iter)) yield only the objects
    /// whose component changed after `since`, and `added` only the objects
    /// added after it. Without it, they yield every object (it is
    /// [`ChangeTick::START`]).
    ///
    /// Pass the [`ComponentView::change_tick`] of an earlier view of the same
    /// components: holding their locks, it is ordered against every view that
    /// writes them, so no change is missed.
    #[must_use]
    pub fn with_since(mut self, since: ChangeTick) -> Self {
        for view in self.object_container_views.iter_mut() {
            view.set_since(since);
        }
        self.since = since;
        self
    }

    /// The tick `changed` and `added` entries compare against: they select
    /// what changed, or was added, after it.
    /// See [`ComponentView::with_since`].
    pub fn since(&self) -> ChangeTick {
        self.since
    }

    /// The number of component types the view was made for.
    pub fn number_of_components(&self) -> usize {
        self.number_of_components
    }

    /// The number of objects in the view, in every object type it covers.
    #[inline]
    pub fn len(&self) -> usize {
        self.object_container_views
            .iter()
            .map(ObjectContainerView::len)
            .sum()
    }

    /// Whether the view has no objects.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The view's part in each object type it covers: those that have all
    /// its components, apart from the optional ones.
    #[inline]
    pub fn object_container_views_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut ObjectContainerView<'a, L>> {
        self.object_container_views.iter_mut()
    }

    /// The view's part in one object type, if the view covers it (see
    /// [`ComponentView::object_container_views_mut`]).
    #[inline]
    pub fn object_container_view_mut(
        &mut self,
        object_container_index: ObjectContainerIndex,
    ) -> Option<&mut ObjectContainerView<'a, L>> {
        self.object_container_views_mut()
            .find(|view| view.object_container_index() == object_container_index)
    }
}

impl<L: AccessListTail> Drop for ComponentView<'_, L> {
    /// Commits the writes and removals made through its handles, releases
    /// its locks, and, if it removed objects that someone subscribes to the
    /// removals of, tries to apply them. Then (`_notify`) wakes the tasks
    /// waiting for its locks, or for its operations.
    fn drop(&mut self) {
        // Forgotten before the locks are released: a released lock is never
        // taken for held.
        drop(self.holding.take());
        // The object types it removed objects from: applied right away if
        // anyone subscribes to the removals, so they receive them as soon as
        // possible. Everything else waits for the next access, which applies
        // it before it can be seen.
        let removed_from: InlineVec<usize, 4> = self
            .object_container_views
            .iter()
            .filter(|view| view.has_removals())
            .map(|view| view.object_container_index().position)
            .collect();
        drop(std::mem::take(&mut self.object_container_views));
        // A destructor that panics while applying would abort an unwinding
        // thread: the next access applies them instead.
        if !removed_from.is_empty() && !std::thread::panicking() {
            self.container
                .apply_removals_for_subscribers(removed_from.iter().copied());
        }
    }
}
