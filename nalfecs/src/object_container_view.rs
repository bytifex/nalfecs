use std::{any::Any, marker::PhantomData, ops::Deref, rc::Rc};

use parking_lot::{MappedRwLockReadGuard, MappedRwLockWriteGuard, RwLock};

use crate::{
    __private::{self, ChangeTicks, ComponentAccessType, LockMode, ObjectPositions},
    ChangeTick, ComponentContainer, ObjectContainerIndex, ObjectIndex,
    ObjectIndexInObjectContainer, TrackedComponents,
    change_tick::ViewTick,
    inline_vec::InlineVec,
    lock_tracking::HeldView,
};

/// The lock guards of a view part, in view order: `None` for an optional
/// component the object type does not have. Up to 4 are kept inline, so
/// that locking a view of a few components allocates nothing.
pub(crate) type Guards<'a> = InlineVec<Option<ComponentContainerGuard<'a>>, 4>;

/// A locked component container, of any component type.
pub enum ComponentContainerGuard<'a> {
    /// Locked for reading.
    Immutable(MappedRwLockReadGuard<'a, dyn Any>),
    /// Locked for writing.
    Mutable(MappedRwLockWriteGuard<'a, dyn Any>),
    /// Locked for reading once, for several views locked together.
    Shared(Rc<MappedRwLockReadGuard<'a, dyn Any>>),
}

impl<'a> ComponentContainerGuard<'a> {
    /// `None` only if `mode` is [`LockMode::Try`] and the lock is held.
    pub fn lock<T: 'static>(
        lock: &'a RwLock<T>,
        access: ComponentAccessType,
        mode: LockMode,
    ) -> Option<Self> {
        Some(match access {
            ComponentAccessType::Immutable => Self::Immutable(parking_lot::RwLockReadGuard::map(
                __private::read(lock, mode)?,
                |container| container as &dyn Any,
            )),
            ComponentAccessType::Mutable => Self::Mutable(parking_lot::RwLockWriteGuard::map(
                __private::write(lock, mode)?,
                |container| container as &mut dyn Any,
            )),
        })
    }

    /// The returned reference borrows the guard, so it cannot outlive the lock.
    fn as_immutable<ComponentType: 'static>(&self) -> Option<&ComponentContainer<ComponentType>> {
        match self {
            ComponentContainerGuard::Immutable(guard) => guard.downcast_ref(),
            ComponentContainerGuard::Shared(guard) => guard.downcast_ref(),
            ComponentContainerGuard::Mutable(_guard) => None,
        }
    }

    /// The returned reference borrows the guard mutably, so it cannot outlive
    /// the lock and cannot be aliased.
    fn as_mutable<ComponentType: 'static>(
        &mut self,
    ) -> Option<&mut ComponentContainer<ComponentType>> {
        match self {
            ComponentContainerGuard::Immutable(_) | ComponentContainerGuard::Shared(_) => None,
            ComponentContainerGuard::Mutable(guard) => guard.downcast_mut(),
        }
    }
}

/// The shared lock on where an object type's objects are stored: taken once
/// for several views locked together, which then share it.
pub(crate) enum Objects<'a> {
    Owned(parking_lot::RwLockReadGuard<'a, ObjectPositions>),
    Shared(Rc<parking_lot::RwLockReadGuard<'a, ObjectPositions>>),
}

impl Deref for Objects<'_> {
    type Target = ObjectPositions;

    #[inline]
    fn deref(&self) -> &ObjectPositions {
        match self {
            Objects::Owned(guard) => guard,
            Objects::Shared(guard) => guard,
        }
    }
}

/// One object type's part of a [`ComponentView`](crate::ComponentView): the
/// locks of its component containers. Every reference handed out borrows
/// from this value, so the locks are held as long as any reference is alive.
///
/// Usually read through [`object_container_iter!`](crate::object_container_iter).
/// `L` is the view's component list (see [`ComponentList`](crate::ComponentList)).
///
/// The components are stored densely: position `i` of every component
/// container belongs to the object `object_indices()[i]`.
pub struct ObjectContainerView<'a, L> {
    object_container_index: ObjectContainerIndex,
    /// Shared lock on where the objects are stored. Held for the whole view:
    /// applying queued operations needs it exclusively.
    objects: Objects<'a>,
    /// `None` for an optional component this object type does not have.
    component_containers: Guards<'a>,
    /// The tick of the view: changes made through it are recorded with it.
    change_tick: ViewTick<'a>,
    /// The tick `changed` and `added` entries compare against: they select
    /// what changed, or was added, after it.
    since: ChangeTick,
    _held_view: HeldView,
    _list: PhantomData<fn() -> L>,
}

impl<'a, L> ObjectContainerView<'a, L> {
    pub(crate) fn new(
        object_container_index: ObjectContainerIndex,
        objects: Objects<'a>,
        component_containers: Guards<'a>,
        change_ticks: &'a ChangeTicks,
    ) -> Self {
        Self {
            object_container_index,
            objects,
            component_containers,
            change_tick: ViewTick::new(None, change_ticks),
            since: ChangeTick::START,
            _held_view: HeldView::new(),
            _list: PhantomData,
        }
    }

    /// The same part, for a view of the component list `M`: for locking
    /// several views at once, whose parts are locked before their lists
    /// are known.
    #[inline]
    pub(crate) fn with_list<M>(self) -> ObjectContainerView<'a, M> {
        ObjectContainerView {
            object_container_index: self.object_container_index,
            objects: self.objects,
            component_containers: self.component_containers,
            change_tick: self.change_tick,
            since: self.since,
            _held_view: self._held_view,
            _list: PhantomData,
        }
    }

    pub(crate) fn set_change_tick(&mut self, change_tick: Option<ChangeTick>) {
        self.change_tick.set(change_tick);
    }

    pub(crate) fn set_since(&mut self, since: ChangeTick) {
        self.since = since;
    }

    /// The tick of the view, see
    /// [`ComponentView::change_tick`](crate::ComponentView::change_tick):
    /// the same tick, if the view writes a tracked component; otherwise this
    /// part takes its own when first asked, which is just as valid.
    pub fn change_tick(&self) -> ChangeTick {
        self.change_tick.get()
    }

    /// The tick `changed` and `added` entries compare against: they select
    /// what changed, or was added, after it.
    /// See [`ComponentView::with_since`](crate::ComponentView::with_since).
    pub fn since(&self) -> ChangeTick {
        self.since
    }

    /// The object type (object container) this part of the view is in.
    pub fn object_container_index(&self) -> ObjectContainerIndex {
        self.object_container_index
    }

    /// The number of component types the view was made for.
    pub fn number_of_components(&self) -> usize {
        self.component_containers.len()
    }

    /// The number of objects.
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// Whether there are no objects.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// The object at each position of the component containers.
    pub fn object_indices(&self) -> &[ObjectIndexInObjectContainer] {
        self.objects.indices()
    }

    /// For each position of the component containers, whether its object was
    /// added after `since` (see [`ChangeTick`]).
    pub fn added_since(&self, since: ChangeTick) -> impl Iterator<Item = bool> + '_ {
        self.objects.added_since(since)
    }

    /// The position of the object at `index` in the component containers, if
    /// the object exists.
    pub fn position_of(&self, index: ObjectIndexInObjectContainer) -> Option<usize> {
        self.objects.position_of(index)
    }

    /// The [`ObjectIndex`] of an object of this object type.
    pub fn object_index(
        &self,
        object_index_in_object_container: ObjectIndexInObjectContainer,
    ) -> ObjectIndex {
        ObjectIndex::new(
            self.object_container_index,
            object_index_in_object_container,
        )
    }

    /// The `index`-th component of the view (in view descriptor order), if
    /// it is a `T` locked for reading. `None` also for an optional component
    /// this object type does not have.
    pub fn component_container<T: 'static>(&self, index: usize) -> Option<&ComponentContainer<T>> {
        self.component_containers
            .get(index)?
            .as_ref()?
            .as_immutable()
    }

    /// Like [`ObjectContainerView::component_container`], but panics
    /// instead of returning `None`.
    #[track_caller]
    pub fn component_container_unchecked<T: 'static>(
        &self,
        index: usize,
    ) -> &ComponentContainer<T> {
        self.component_container(index)
            .unwrap_or_else(|| wrong_component_type::<T>(index, false))
    }

    /// The `index`-th component of the view (in view descriptor order), if
    /// it is a `T` locked for writing. `None` also for an optional component
    /// this object type does not have. Only one at a time; use
    /// [`ObjectContainerView::split`] for several.
    ///
    /// # Panics
    ///
    /// If the component is change-tracked: it can only be written through
    /// the accessors of [`Mut`](crate::Mut).
    #[track_caller]
    pub fn component_container_mut<T: 'static>(
        &mut self,
        index: usize,
    ) -> Option<&mut ComponentContainer<T>> {
        let container = self
            .component_containers
            .get_mut(index)?
            .as_mut()?
            .as_mutable::<T>()?;
        assert_not_tracked(container);
        Some(container)
    }

    /// Like [`ObjectContainerView::component_container_mut`], but panics
    /// instead of returning `None`.
    #[track_caller]
    pub fn component_container_mut_unchecked<T: 'static>(
        &mut self,
        index: usize,
    ) -> &mut ComponentContainer<T> {
        self.component_container_mut(index)
            .unwrap_or_else(|| wrong_component_type::<T>(index, true))
    }

    /// Splits the borrow of this value so every component container can be
    /// accessed at the same time (some of them mutably). Containers must be
    /// taken in the order of the view descriptor.
    pub fn split(&mut self) -> ComponentContainerSplitter<'_, 'a> {
        ComponentContainerSplitter {
            objects: &self.objects,
            guards: self.component_containers.iter_mut().enumerate(),
            change_tick: &self.change_tick,
        }
    }
}

/// Hands out disjoint borrows of the component containers held by an
/// [`ObjectContainerView`], one per component, in view descriptor order.
pub struct ComponentContainerSplitter<'b, 'a> {
    objects: &'b ObjectPositions,
    guards: std::iter::Enumerate<std::slice::IterMut<'b, Option<ComponentContainerGuard<'a>>>>,
    /// The tick of the view.
    change_tick: &'b ViewTick<'a>,
}

impl<'b, 'a> ComponentContainerSplitter<'b, 'a> {
    /// See [`ObjectContainerView::object_indices`].
    pub fn object_indices(&self) -> &'b [ObjectIndexInObjectContainer] {
        self.objects.indices()
    }

    /// See [`ObjectContainerView::position_of`].
    pub fn position_of(&self, index: ObjectIndexInObjectContainer) -> Option<usize> {
        self.objects.position_of(index)
    }

    /// See [`ObjectContainerView::added_since`]. Borrows the view, not the
    /// splitter.
    pub fn added_since(&self, since: ChangeTick) -> impl Iterator<Item = bool> + use<'b> {
        self.objects.added_since(since)
    }

    /// The next component of the view, which must be a `T` locked for
    /// reading.
    ///
    /// # Panics
    ///
    /// If it is not, if it is an optional component this object type does
    /// not have (use [`Self::next_optional_immutable`]), or if there are no
    /// more components.
    #[track_caller]
    pub fn next_immutable<T: 'static>(&mut self) -> &'b ComponentContainer<T> {
        let (index, guard) = self.next_guard();
        let guard: &'b Option<ComponentContainerGuard<'a>> = guard;
        let Some(guard) = guard else {
            missing_component::<T>(index)
        };
        guard
            .as_immutable()
            .unwrap_or_else(|| wrong_component_type::<T>(index, false))
    }

    /// The next component of the view, which must be a `T` locked for
    /// writing.
    ///
    /// # Panics
    ///
    /// If it is not, if it is an optional component this object type does
    /// not have (use [`Self::next_optional_mutable`]), if it is change-tracked
    /// (use [`Self::next_tracked_mutable`]), or if there are no more
    /// components.
    #[track_caller]
    pub fn next_mutable<T: 'static>(&mut self) -> &'b mut ComponentContainer<T> {
        let (index, guard) = self.next_guard();
        let Some(guard) = guard else {
            missing_component::<T>(index)
        };
        let container = guard
            .as_mutable()
            .unwrap_or_else(|| wrong_component_type::<T>(index, true));
        assert_not_tracked(container);
        container
    }

    /// The next component of the view, which must be a `T` locked for
    /// writing, through [`Mut`](crate::Mut)s: the only way to write a
    /// change-tracked component, and they record the changes. For components
    /// that are not change-tracked, they just write.
    ///
    /// # Panics
    ///
    /// Like [`Self::next_mutable`].
    #[track_caller]
    pub fn next_tracked_mutable<T: 'static>(&mut self) -> TrackedComponents<'b, T> {
        let (index, guard) = self.next_guard();
        let Some(guard) = guard else {
            missing_component::<T>(index)
        };
        guard
            .as_mutable()
            .unwrap_or_else(|| wrong_component_type::<T>(index, true))
            .tracked_mut(self.change_tick)
    }

    /// Like [`Self::next_tracked_mutable`], or `None` if it is an optional
    /// component this object type does not have.
    ///
    /// # Panics
    ///
    /// Like [`Self::next_optional_mutable`].
    #[track_caller]
    pub fn next_optional_tracked_mutable<T: 'static>(
        &mut self,
    ) -> Option<TrackedComponents<'b, T>> {
        let (index, guard) = self.next_guard();
        let guard = guard.as_mut()?;
        Some(
            guard
                .as_mutable()
                .unwrap_or_else(|| wrong_component_type::<T>(index, true))
                .tracked_mut(self.change_tick),
        )
    }

    /// The next component of the view, which must be a `T` locked for
    /// reading, or `None` if it is an optional component this object type
    /// does not have.
    ///
    /// # Panics
    ///
    /// If it is not a `T` locked for reading, or if there are no more
    /// components.
    #[track_caller]
    pub fn next_optional_immutable<T: 'static>(&mut self) -> Option<&'b ComponentContainer<T>> {
        let (index, guard) = self.next_guard();
        let guard: &'b Option<ComponentContainerGuard<'a>> = guard;
        let guard = guard.as_ref()?;
        Some(
            guard
                .as_immutable()
                .unwrap_or_else(|| wrong_component_type::<T>(index, false)),
        )
    }

    /// The next component of the view, which must be a `T` locked for
    /// writing, or `None` if it is an optional component this object type
    /// does not have.
    ///
    /// # Panics
    ///
    /// If it is not a `T` locked for writing, if it is change-tracked (use
    /// [`Self::next_optional_tracked_mutable`]), or if there are no more
    /// components.
    #[track_caller]
    pub fn next_optional_mutable<T: 'static>(&mut self) -> Option<&'b mut ComponentContainer<T>> {
        let (index, guard) = self.next_guard();
        let guard = guard.as_mut()?;
        let container = guard
            .as_mutable()
            .unwrap_or_else(|| wrong_component_type::<T>(index, true));
        assert_not_tracked(container);
        Some(container)
    }

    #[track_caller]
    fn next_guard(&mut self) -> (usize, &'b mut Option<ComponentContainerGuard<'a>>) {
        self.guards
            .next()
            .unwrap_or_else(|| panic!("the view has fewer components than requested"))
    }
}

/// Tracked components can only be written through `Mut`, which records the
/// changes: a plain `&mut` would let writes go unrecorded.
#[track_caller]
fn assert_not_tracked<T>(container: &ComponentContainer<T>) {
    assert!(
        !container.is_tracked(),
        "nalfecs: `{}` is change-tracked in this object type, so it can only be written through \
         `Mut::change` and `Mut::set`: request it as `track mut`",
        std::any::type_name::<T>()
    );
}

#[track_caller]
fn wrong_component_type<T>(index: usize, mutable: bool) -> ! {
    let access = if mutable { "mut " } else { "" };
    panic!(
        "Component type at index {index} is not of type `{access}{}`",
        std::any::type_name::<T>()
    )
}

#[track_caller]
fn missing_component<T>(index: usize) -> ! {
    panic!(
        "the component at index {index}, `{}`, is optional in the view, and this object type does \
         not have it: request it as optional, with `?`",
        std::any::type_name::<T>()
    )
}
