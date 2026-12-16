use std::{any::Any, ops::Deref, rc::Rc};

use parking_lot::{MappedRwLockReadGuard, MappedRwLockWriteGuard, RwLock};

use crate::{
    __private::{
        self, ChangeTicks, ComponentAccessType, ComponentContainerId, LockMode, ObjectPositions,
    },
    ChangeTick, ComponentContainer, ComponentContainerMut, ObjectContainer, ObjectContainerIndex,
    ObjectIndex, ObjectIndexInObjectContainer, ObjectRef, TrackedComponents,
    change_tick::ViewTick,
    component_list::AccessListTail,
    inline_vec::InlineVec,
    lock_tracking::HeldView,
    writes::Removals,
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
    /// Locks `lock`, the component container `id`. `None` only if `mode`
    /// is [`LockMode::Try`] and the lock is held.
    ///
    /// # Panics
    ///
    /// If waiting for it would deadlock.
    #[track_caller]
    pub fn lock<T: 'static>(
        lock: &'a RwLock<T>,
        access: ComponentAccessType,
        mode: LockMode<'_>,
        id: ComponentContainerId,
    ) -> Option<Self> {
        let id = __private::component_lock(id);
        Some(match access {
            ComponentAccessType::Immutable => Self::Immutable(parking_lot::RwLockReadGuard::map(
                __private::read(lock, mode, id)?,
                |container| container as &dyn Any,
            )),
            ComponentAccessType::Mutable => Self::Mutable(parking_lot::RwLockWriteGuard::map(
                __private::write(lock, mode, id)?,
                |container| container as &mut dyn Any,
            )),
        })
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

/// The guard of a component container a view reads, cast to its type;
/// shared, and cast on access, if several views locked together read it.
#[doc(hidden)]
pub enum ReadGuard<'a, T> {
    Owned(MappedRwLockReadGuard<'a, ComponentContainer<T>>),
    Shared(Rc<MappedRwLockReadGuard<'a, dyn Any>>),
}

impl<T: 'static> ReadGuard<'_, T> {
    #[inline(always)]
    pub(crate) fn get(&self) -> &ComponentContainer<T> {
        match self {
            ReadGuard::Owned(guard) => guard,
            ReadGuard::Shared(guard) => guard
                .downcast_ref()
                .expect("the component container of the entry"),
        }
    }
}

/// One object type's part of a view, locked before the view's component
/// list is known: its guards are not cast yet.
pub(crate) struct LockedPart<'a> {
    pub(crate) object_container: &'a dyn ObjectContainer,
    pub(crate) object_container_index: ObjectContainerIndex,
    pub(crate) objects: Objects<'a>,
    pub(crate) guards: Guards<'a>,
}

impl<'a> LockedPart<'a> {
    /// The part of a view of the component list `L`, which the guards were
    /// locked for.
    #[inline]
    pub(crate) fn into_view<L: AccessListTail>(
        self,
        change_ticks: &'a ChangeTicks,
    ) -> ObjectContainerView<'a, L> {
        let mut guards = self.guards;
        let mut guards = guards.drain();
        let component_containers = L::guards(&mut guards);
        debug_assert!(guards.next().is_none(), "a guard per entry");
        drop(guards);
        ObjectContainerView {
            object_container: self.object_container,
            writes: Default::default(),
            removals: Removals::default(),
            object_container_index: self.object_container_index,
            objects: self.objects,
            component_containers,
            change_tick: ViewTick::new(None, change_ticks),
            since: ChangeTick::START,
            _held_view: HeldView::new(),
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
pub struct ObjectContainerView<'a, L: AccessListTail> {
    /// Where the writes and removals made through its handles are committed
    /// when it is dropped.
    object_container: &'a dyn ObjectContainer,
    writes: L::Writes,
    removals: Removals,
    object_container_index: ObjectContainerIndex,
    /// Shared lock on where the objects are stored. Held for the whole view:
    /// applying queued operations needs it exclusively.
    objects: Objects<'a>,
    /// The guards of the entries, cast to their component containers.
    component_containers: L::Guards<'a>,
    /// The tick of the view: changes made through it are recorded with it.
    change_tick: ViewTick<'a>,
    /// The tick `changed` and `added` entries compare against: they select
    /// what changed, or was added, after it.
    since: ChangeTick,
    _held_view: HeldView,
}

impl<L: AccessListTail> std::fmt::Debug for ObjectContainerView<'_, L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectContainerView")
            .field("object_container_index", &self.object_container_index)
            .field("len", &self.len())
            .field("since", &self.since)
            .finish_non_exhaustive()
    }
}

impl<'a, L: AccessListTail> ObjectContainerView<'a, L> {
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
        L::LEN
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

    /// The `index`-th component of the view (in view descriptor order), for
    /// reading, if it is a `T`, whether the view reads or writes it. `None`
    /// also for an optional component this object type does not have.
    pub fn component_container<T: 'static>(&self, index: usize) -> Option<&ComponentContainer<T>> {
        L::any(&self.component_containers, index)?.downcast_ref()
    }

    /// Like [`ObjectContainerView::component_container`], but panics
    /// instead of returning `None`.
    ///
    /// # Panics
    ///
    /// If the `index`-th component is not a `T`, or is an optional
    /// component this object type does not have.
    #[track_caller]
    pub fn expect_component_container<T: 'static>(&self, index: usize) -> &ComponentContainer<T> {
        self.component_container(index)
            .unwrap_or_else(|| wrong_component_type::<T>(index, false))
    }

    /// The components of the `index`-th entry of the view (in view
    /// descriptor order), in storage order, if it is a `T` locked for
    /// writing. `None` also for an optional component this object type does
    /// not have. Only one at a time; use [`ObjectContainerView::split`] for
    /// several.
    ///
    /// A slice, not the [`ComponentContainer`]: the components can be
    /// written, but not added, removed or replaced as a whole, which would
    /// separate them from their objects.
    ///
    /// # Panics
    ///
    /// If the component is change-tracked: it can only be written through
    /// the accessors of [`Mut`](crate::Mut).
    #[track_caller]
    pub fn component_container_mut<T: 'static>(&mut self, index: usize) -> Option<&mut [T]> {
        let container: &mut ComponentContainer<T> =
            L::any_mut(&mut self.component_containers, index)?.downcast_mut()?;
        assert_not_tracked(container);
        Some(container.as_mut_slice())
    }

    /// Like [`ObjectContainerView::component_container_mut`], but panics
    /// instead of returning `None`.
    ///
    /// # Panics
    ///
    /// If the `index`-th component is not a `T` locked for writing, is an
    /// optional component this object type does not have, or is
    /// change-tracked.
    #[track_caller]
    pub fn expect_component_container_mut<T: 'static>(&mut self, index: usize) -> &mut [T] {
        self.component_container_mut(index)
            .unwrap_or_else(|| wrong_component_type::<T>(index, true))
    }

    /// Splits the borrow of this value so every component container can be
    /// accessed at the same time (some of them mutably): returns the object
    /// positions, and the component containers nested like the component
    /// list, like `(&ComponentContainer<A>, (ComponentContainerMut<B>,
    /// ()))`. Optional entries are `Option`s, `None` if this object type does
    /// not have the component.
    ///
    /// A written container ([`ComponentContainerMut`]) can only be read until
    /// it is passed through [`ComponentContainerSplitter::untracked`] (which
    /// panics if it is change-tracked) or
    /// [`ComponentContainerSplitter::tracked`] (whose [`Mut`](crate::Mut)s
    /// record the changes), as the macros do. So a change-tracked component
    /// cannot be written without recording it.
    #[inline]
    pub fn split(&mut self) -> (ComponentContainerSplitter<'_, 'a>, L::Refs<'_>) {
        (
            ComponentContainerSplitter {
                object_container_index: self.object_container_index,
                objects: &self.objects,
                removals: &self.removals,
                pool: self
                    .object_container
                    .write_pool(&crate::__private::Token::new()),
                change_tick: &self.change_tick,
            },
            L::refs(
                &mut self.component_containers,
                &self.writes,
                self.object_container
                    .write_pool(&crate::__private::Token::new()),
                self.objects.indices(),
            ),
        )
    }
}

impl<L: AccessListTail> ObjectContainerView<'_, L> {
    /// Whether objects were removed through its handles.
    pub(crate) fn has_removals(&self) -> bool {
        !self.removals.borrow().is_empty()
    }
}

impl<L: AccessListTail> Drop for ObjectContainerView<'_, L> {
    /// Commits the writes made through its handles, then its removals,
    /// before its locks are released.
    fn drop(&mut self) {
        let mut batches: InlineVec<crate::__private::WriteBatchBox, 4> = InlineVec::new();
        L::take_writes(&mut self.writes, &mut |batch| batches.push(batch));
        let mut removals = std::mem::take(self.removals.get_mut());
        if batches.is_empty() && removals.is_empty() {
            return;
        }
        let token = &crate::__private::Token::new();
        self.object_container
            .commit_view(token, &mut batches.drain(), &mut removals.drain(..));
        self.object_container
            .write_pool(token)
            .put_removals(removals);
    }
}

/// The object positions of an [`ObjectContainerView`], borrowed alongside
/// its component containers (see [`ObjectContainerView::split`]).
pub struct ComponentContainerSplitter<'b, 'a> {
    object_container_index: ObjectContainerIndex,
    objects: &'b ObjectPositions,
    /// The removals made through the view's object handles.
    removals: &'b Removals,
    /// Where those come from.
    pool: &'b crate::writes::WritePool,
    /// The tick of the view.
    change_tick: &'b ViewTick<'a>,
}

impl<'b> ComponentContainerSplitter<'b, '_> {
    /// The handle of the object `index`, for `container_iter!`.
    #[doc(hidden)]
    #[inline(always)]
    pub fn object_ref(&self, index: ObjectIndexInObjectContainer) -> ObjectRef<'b> {
        ObjectRef::new(self.object_container_index, index, self.removals, self.pool)
    }

    /// See [`ObjectContainerView::object_indices`].
    #[inline]
    pub fn object_indices(&self) -> &'b [ObjectIndexInObjectContainer] {
        self.objects.indices()
    }

    /// See [`ObjectContainerView::position_of`].
    #[inline]
    pub fn position_of(&self, index: ObjectIndexInObjectContainer) -> Option<usize> {
        self.objects.position_of(index)
    }

    /// See [`ObjectContainerView::added_since`]. Borrows the view, not the
    /// splitter.
    pub fn added_since(&self, since: ChangeTick) -> impl Iterator<Item = bool> + use<'b> {
        self.objects.added_since(since)
    }

    /// The components of a written component container, in storage order,
    /// to write directly. A slice, so that they can be written but not
    /// added, removed or replaced as a whole.
    ///
    /// # Panics
    ///
    /// If it is change-tracked: write it through [`Self::tracked`].
    #[inline]
    #[track_caller]
    pub fn untracked<T>(&self, container: ComponentContainerMut<'b, T>) -> &'b mut [T] {
        let container = container.into_inner();
        assert_not_tracked(container);
        container.as_mut_slice()
    }

    /// The components of a written component container, in storage order,
    /// recorded as changed if they are change-tracked: every one of them,
    /// as writes through a slice cannot be told apart from reads. For
    /// [`Container::component_iter_mut`](crate::Container::component_iter_mut).
    #[inline]
    pub(crate) fn all_changed<T>(&self, container: ComponentContainerMut<'b, T>) -> &'b mut [T] {
        self.tracked(container).into_all_changed()
    }

    /// A written component container, to write through
    /// [`Mut`](crate::Mut)s: the only way to write a change-tracked
    /// component, and they record the changes. For components that are not
    /// change-tracked, they just write.
    #[inline]
    pub fn tracked<T>(&self, container: ComponentContainerMut<'b, T>) -> TrackedComponents<'b, T> {
        container.into_inner().tracked_mut(self.change_tick)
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
        "nalfecs: the component at index {index} of the view is not a `{access}{}`",
        std::any::type_name::<T>()
    )
}
