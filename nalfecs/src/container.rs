use std::{
    any::{Any, TypeId},
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    rc::Rc,
    sync::Arc,
};

use crate::{
    __private::{
        self, ChangeTicks, ComponentAccessType, LockMode, PendingOperation, RemovalSubscribers,
        Token,
    },
    ComponentIter, ComponentIterMut, ComponentList, ComponentView, ComponentViewDescriptor,
    MissingContainerForObjectType, Object, ObjectContainer, ObjectContainerFor,
    ObjectContainerIndex, ObjectIndex, ObjectNotAdded, Read, ViewDescriptors, WouldBlock, Write,
    component_access::ComponentAccess,
    component_iter::Slices,
    component_list::{AccessList, ReadOnlyAccessList},
    component_view::Parts,
    component_view_descriptor::Plan,
    component_view_descriptor_for_object_container::{
        ComponentContainerId, ComponentViewDescriptorForObjectContainer,
    },
    deadlock::{Blocking, LockKey, Need, OBJECTS_LOCK, WaitGraph, component_lock, merge},
    inline_vec::InlineVec,
    lock_async::{LockView, NotifyIfUnwinding, Task, Waiters},
    lock_tracking::{ViewAcquisition, assert_can_block_on_locks},
    object_container_index::ContainerId,
    object_container_view::{ComponentContainerGuard, Guards, LockedPart, Objects},
    removal::{Queue, RemovalReceiver},
    view_descriptors::ReadOnlyViewDescriptors,
};

/// # Reading and writing
///
/// Views ([`Container::lock_view`]) only read. Writes, adds and removes are
/// queued ([`ComponentRef::set_later`](crate::ComponentRef::set_later),
/// [`ComponentRef::update_later`](crate::ComponentRef::update_later),
/// [`ObjectRef::remove_later`](crate::ObjectRef::remove_later),
/// [`Container::add_later`], [`Container::remove_later`]), and applied by
/// the next access of their object type; a view does not start while
/// operations that change what it reads are queued (see
/// [the crate's documentation](crate#when-operations-are-applied)).
/// [`Container::update_all_later`] queues one update of every object of
/// some object types, and [`Container::write`] writes in place, right
/// away.
///
/// # Locking
///
/// Views ([`Container::lock_view`], [`Container::component_iter`], ...),
/// writing in place and [`Container::apply_pending`] wait for the component
/// locks they need, blocking the thread. Never do any of them while the same
/// thread holds a view: that can deadlock, so it panics instead (in every
/// build). To hold several views, lock them together:
/// [`Container::lock_view`] takes a tuple of view descriptors. Queuing and
/// [`Container::try_lock_view`] never wait, and
/// [`Container::lock_view_async`] waits by yielding to the executor, never
/// by blocking the thread.
///
/// Make one with [`Container::builder`], or [`Container::new`]. Clones
/// share the same objects.
#[derive(Clone)]
pub struct Container(Arc<Inner>);

struct Inner {
    id: ContainerId,
    object_containers: Vec<Box<dyn ObjectContainer>>,
    /// The component types of each object container, in field order.
    component_type_ids: Vec<Vec<TypeId>>,
    /// Whether each component of each object container is change-tracked.
    tracked_components: Vec<Vec<bool>>,
    /// Hands out the ticks of change detection.
    change_ticks: ChangeTicks,
    /// The subscribers to the removals of each object container.
    removal_subscribers: Vec<RemovalSubscribers>,
    /// The tasks waiting in `Container::lock_view_async`.
    waiters: Waiters,
    /// What tasks hold and wait for, to find deadlocks (see
    /// `crate::deadlock`).
    wait_graph: WaitGraph,
}

impl Container {
    /// A container of the given object containers, one for each object type
    /// it stores. [`Container::builder`] names the object types instead.
    ///
    /// ```
    /// # use nalfecs::{Container, ObjectContainer};
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { position: Position }
    /// # #[nalfecs::object]
    /// # pub struct Wall { position: Position }
    /// let container = Container::new([
    ///     Box::new(BallContainer::new()) as Box<dyn ObjectContainer>,
    ///     Box::new(WallContainer::new()) as Box<dyn ObjectContainer>,
    /// ]);
    /// ```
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
        let tracked_components = object_containers
            .iter()
            .map(|container| container.tracked_components())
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

        let id = ContainerId::unique();
        let removal_subscribers = (0..object_containers.len())
            .map(|position| {
                RemovalSubscribers::new(ObjectContainerIndex {
                    container_id: id,
                    position,
                })
            })
            .collect();
        Container(Arc::new(Inner {
            id,
            object_containers,
            component_type_ids,
            tracked_components,
            change_ticks: ChangeTicks::default(),
            removal_subscribers,
            waiters: Waiters::default(),
            wait_graph: WaitGraph::default(),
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

    /// The object container at `position`.
    pub(crate) fn object_container_at(&self, position: usize) -> &dyn ObjectContainer {
        &*self.0.object_containers[position]
    }

    /// A container that stores objects of each of the object types `with`
    /// names:
    ///
    /// ```
    /// # pub struct Position(pub f32);
    /// #[nalfecs::object]
    /// pub struct Ball { position: Position }
    ///
    /// #[nalfecs::object]
    /// pub struct Wall { position: Position }
    ///
    /// let container = nalfecs::Container::builder().with::<Ball>().with::<Wall>().build();
    /// ```
    pub fn builder() -> ContainerBuilder {
        ContainerBuilder {
            object_containers: Vec::new(),
        }
    }

    /// The object container of the object at `index`, if `index` was made by
    /// this container (or a clone of it).
    pub(crate) fn object_container_of(&self, index: ObjectIndex) -> Option<&dyn ObjectContainer> {
        let index = index.object_container_index;
        (index.container_id == self.0.id).then(|| self.object_container_at(index.position))
    }

    /// Describes a view of the components in `components`, in every object
    /// type that has all of them (the optional ones aside). Write
    /// `components` with [`type_descriptors!`](crate::type_descriptors).
    /// Lock it with [`Container::lock_view`]; make it once and reuse it.
    ///
    /// # Panics
    ///
    /// If a component type is listed more than once under different names
    /// (like a type alias), because locking it twice would deadlock. Listing
    /// the same name twice is a compile error.
    #[track_caller]
    #[must_use]
    pub fn view_descriptor<L: AccessList>(
        &self,
        components: ComponentList<L>,
    ) -> ComponentViewDescriptor<L> {
        let _ = components;
        self.view_descriptor_of(&L::accesses(), None)
    }

    /// [`Container::view_descriptor`] of `component_accesses`, which must
    /// be `L`'s; only of the object type at `only`, if given. Lets
    /// [`Container::component_iter`] and [`Container::component`] pass them
    /// without allocating: a descriptor of one object type allocates
    /// nothing.
    #[track_caller]
    fn view_descriptor_of<L>(
        &self,
        component_accesses: &[ComponentAccess],
        only: Option<usize>,
    ) -> ComponentViewDescriptor<L> {
        for (position, access) in component_accesses.iter().enumerate() {
            if let Some(earlier) = component_accesses[..position]
                .iter()
                .position(|earlier| earlier.type_id() == access.type_id())
            {
                panic!(
                    "nalfecs: the components at index {earlier} and {position} of the view are both \
                     `{}` (under different names, like a type alias): a view locks each component \
                     type once, as locking it twice would deadlock",
                    access.type_name(),
                );
            }
        }

        let view_descriptors: Plan = self
            .0
            .component_type_ids
            .iter()
            .enumerate()
            .filter(|&(position, _)| only.is_none_or(|only| only == position))
            .filter_map(|(position, component_type_ids)| {
                let desc = ComponentViewDescriptorForObjectContainer::new(
                    component_type_ids,
                    component_accesses,
                )?;
                Some((self.index(position), desc))
            })
            .collect();

        let read_only = component_accesses.iter().all(|access| !access.is_mutable());
        // Its views need a tick when they are locked: their writes record it.
        let writes_tracked = view_descriptors.iter().any(|(index, desc)| {
            let tracked = &self.0.tracked_components[index.position];
            desc.component_container_accesses()
                .iter()
                .flatten()
                .any(|&(id, access)| {
                    access == ComponentAccessType::Mutable && tracked[usize::from(id)]
                })
        });
        ComponentViewDescriptor::new(
            self.0.id,
            read_only,
            writes_tracked,
            view_descriptors,
            component_accesses.len(),
        )
    }

    /// `view_desc` again, for this container, if another one made it: it
    /// lists the object containers of the one that made it.
    pub(crate) fn view_descriptor_if_foreign<L: AccessList>(
        &self,
        view_desc: &ComponentViewDescriptor<L>,
    ) -> Option<ComponentViewDescriptor<L>> {
        (view_desc.container_id() != self.0.id)
            .then(|| self.view_descriptor(ComponentList::<L>::new()))
    }

    /// Locks the components of every object type matching `view_desc` for
    /// reading, waiting for them if needed, and returns the view. The locks
    /// are held until the view is dropped. The operations queued on those
    /// object types are applied first, waiting for their locks too.
    ///
    /// # Several views
    ///
    /// A thread can hold only one view at a time (see [`Container`]'s
    /// locking notes). To use several, such as iterating one object type
    /// while looking up objects of another, lock them together: pass a
    /// tuple of two to twelve view descriptors, and get a tuple of their
    /// views. Their locks are taken together, in the order a single view
    /// takes its own, so this cannot deadlock either.
    ///
    /// Views may cover the same object types: they share the locks they both
    /// take. Views of different object types may name the same component
    /// types, like `Position` here: those are different components.
    ///
    /// ```
    /// # use nalfecs::{Container, ObjectIndex};
    /// pub struct Position(pub f32);
    /// pub struct Health(pub i32);
    /// pub struct Target(pub ObjectIndex);
    ///
    /// #[nalfecs::object]
    /// pub struct Enemy { position: Position, health: Health }
    ///
    /// #[nalfecs::object]
    /// pub struct Arrow { position: Position, target: Target }
    ///
    /// let container = Container::builder().with::<Enemy>().with::<Arrow>().build();
    /// let enemy = container.add_later(Enemy { position: Position(5.0), health: Health(10) }).unwrap();
    /// container.add_later(Arrow { position: Position(5.0), target: Target(enemy) }).unwrap();
    ///
    /// let arrows = container.view_descriptor(nalfecs::type_descriptors!(<Position, Target>));
    /// let enemies = container.view_descriptor(nalfecs::type_descriptors!(<Position, Health>));
    /// // Iterating the arrows while looking up their targets.
    /// let (mut arrows, mut enemies) = container.lock_view((&arrows, &enemies));
    /// for (_arrow, position, target) in nalfecs::container_iter!(<Position, Target>, &mut arrows) {
    ///     if let Some((enemy_position, health)) =
    ///         nalfecs::container_get!(<Position, Health>, &mut enemies, target.0)
    ///     {
    ///         if enemy_position.0 == position.0 {
    ///             health.update_later(|health| health.0 -= 3);
    ///         }
    ///     }
    /// }
    /// # drop((arrows, enemies));
    /// # assert_eq!(container.component_iter::<Health, _>(|healths| healths.map(|h| h.0).sum::<i32>()), 7);
    /// ```
    ///
    /// Two views that read the same components can even be the same view
    /// descriptor, for comparing every object with every other:
    ///
    /// ```
    /// # use nalfecs::Container;
    /// pub struct Position(pub f32);
    ///
    /// #[nalfecs::object]
    /// pub struct Unit { position: Position }
    ///
    /// let container = Container::builder().with::<Unit>().build();
    /// for x in [0.0, 1.0, 5.0] {
    ///     container.add_later(Unit { position: Position(x) }).unwrap();
    /// }
    ///
    /// let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    /// let (mut units, mut others) = container.lock_view((&positions, &positions));
    /// let mut close_pairs = 0;
    /// for (unit, position) in nalfecs::container_iter!(<Position>, &mut units) {
    ///     for (other, other_position) in nalfecs::container_iter!(<Position>, &mut others) {
    ///         if unit != other && (position.0 - other_position.0).abs() < 2.0 {
    ///             close_pairs += 1;
    ///         }
    ///     }
    /// }
    /// assert_eq!(close_pairs, 2);
    /// ```
    ///
    /// # Panics
    ///
    /// - If this thread already holds a view.
    /// - If waiting would deadlock with a task holding views across
    ///   `.await`s (see [`Container::lock_view_async`]).
    /// - If applying the queued operations panics: a destructor of a
    ///   removed component or replaced value, or an `update_later` closure.
    #[track_caller]
    #[must_use]
    pub fn lock_view<D: ReadOnlyViewDescriptors>(&self, view_descs: D) -> D::Views<'_> {
        self.lock_views(view_descs)
    }

    /// [`Container::lock_view`] of any view descriptors, written ones too.
    #[track_caller]
    fn lock_views<D: ViewDescriptors>(&self, view_descs: D) -> D::Views<'_> {
        assert_can_block_on_locks("locking a component view");
        let needs = || view_descs.needs(self);
        view_descs
            .lock(self, self.blocking(&needs), None)
            .expect("waiting for locks always gets them")
    }

    /// Locks the view of one descriptor, for [`ViewDescriptors`]. `None` only
    /// if `mode` is [`LockMode::Try`] and a lock is held.
    #[track_caller]
    pub(crate) fn lock_one_view<L: AccessList>(
        &self,
        view_desc: &ComponentViewDescriptor<L>,
        mode: LockMode<'_>,
        task: Option<&Task<'_>>,
    ) -> Option<ComponentView<'_, L>> {
        let foreign = self.view_descriptor_if_foreign(view_desc);
        let view_desc = foreign.as_ref().unwrap_or(view_desc);
        let parts = view_desc
            .view_descriptors
            .iter()
            .map(|(index, desc)| (index.position, desc.mask()));
        if !self.apply_queues(parts, !mode.is_try(), task) {
            return None;
        }
        // Only waiting needs it, and it checks that no view is held.
        let _acquisition = (!mode.is_try()).then(ViewAcquisition::start);
        // A deadlock found halfway releases the locks taken so far.
        let _unwinding = NotifyIfUnwinding(&self.0.waiters);
        // Held until the locks are released, if the try fails (see `Tries`).
        let _serial = self.0.waiters.tries.serialize(mode);

        let views = view_desc
            .view_descriptors
            .iter()
            .map(|(index, desc)| {
                self.lock_object_container(*index, desc, mode)
                    .map(|part| part.into_view(&self.0.change_ticks))
            })
            .collect::<Option<_>>()?;
        Some(self.view(views, view_desc, task))
    }

    /// Like [`Container::lock_view`], but fails instead of waiting for a
    /// lock. Can be called while holding another view. Takes a view
    /// descriptor, or a tuple of them, like [`Container::lock_view`].
    ///
    /// The operations queued on the views' object types are applied first,
    /// like for [`Container::lock_view`], if that does not have to wait; if
    /// this thread holds another view, the destructors of the components
    /// they remove run while it is held.
    ///
    /// # Errors
    ///
    /// [`WouldBlock`] if a lock the views need is held for writing, or a
    /// thread waits to write it (a waiting writer goes first), or if
    /// operations are queued on their object types that cannot be applied
    /// without waiting.
    ///
    /// # Panics
    ///
    /// If applying the queued operations panics: a destructor of a removed
    /// component or replaced value, or an `update_later` closure.
    #[track_caller]
    pub fn try_lock_view<D: ReadOnlyViewDescriptors>(
        &self,
        view_descs: D,
    ) -> Result<D::Views<'_>, WouldBlock> {
        view_descs.lock(self, LockMode::Try, None).ok_or(WouldBlock)
    }

    /// Like [`Container::lock_view`], for async code: waits for the locks by
    /// yielding to the executor, never by blocking the thread. Takes a view
    /// descriptor, or a tuple of them.
    ///
    /// So it works on any executor, while other tasks hold views, even tasks
    /// on the same thread (on a single-threaded executor, and every task on
    /// the web), where [`Container::lock_view`] panics: waiting there would
    /// block the thread their views can only be dropped on. The task is
    /// woken when a view is dropped, or committed operations are applied, and
    /// tries again.
    ///
    /// ```
    /// # use nalfecs::Container;
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with::<Ball>().build();
    /// # container.add_later(Ball { position: Position(0.0), velocity: Velocity(1.0) }).unwrap();
    /// let movement = container.view_descriptor(nalfecs::type_descriptors!(<Position, Velocity>));
    /// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
    /// let mut view = container.lock_view_async(&movement).await;
    /// for (_ball, position, velocity) in nalfecs::container_iter!(<Position, Velocity>, &mut view) {
    ///     position.set_later(Position(position.0 + velocity.0));
    /// }
    /// # });
    /// ```
    ///
    /// A view still cannot move between threads: a task that can (like one
    /// from `tokio::spawn`) cannot hold it across an `.await`. A task that
    /// stays on its thread (like one from `tokio::task::spawn_local`) can.
    ///
    /// A task may hold views while it awaits another one, but the views it
    /// awaits must not conflict with them, and tasks (or threads) must not
    /// wait for each other's views in a cycle: none of them would ever get
    /// its locks. That is a deadlock, and it panics instead (see the
    /// panics below). Lock such views together, or drop the views a task
    /// holds before it awaits another.
    ///
    /// # Panics
    ///
    /// - If one of the views writes a component that another one uses in
    ///   the same object type.
    /// - If the destructor of a component removed by a committed operation
    ///   panics.
    /// - If waiting would deadlock: if the task waits for views held by
    ///   tasks (or a thread) that wait, directly or through others, for
    ///   views it holds, or if it waits for a view that conflicts with one
    ///   it holds. The task that closes the cycle panics. Tasks are told
    ///   apart by their [`Waker`](std::task::Waker): branches of one task
    ///   (`join!`, `select!`) count as that task, and tasks polled with a
    ///   waker without data, like [`Waker::noop`](std::task::Waker::noop),
    ///   are not checked.
    pub fn lock_view_async<D: ReadOnlyViewDescriptors>(&self, view_descs: D) -> LockView<'_, D> {
        LockView::new(self, view_descs)
    }

    /// The tasks waiting in [`Container::lock_view_async`].
    pub(crate) fn waiters(&self) -> &Waiters {
        &self.0.waiters
    }

    /// Like [`Container::lock_view`], but only locks the object container
    /// that `object_index` belongs to. The view is empty if `object_index`
    /// was made by another `Container`.
    ///
    /// # Panics
    ///
    /// Like [`Container::lock_view`].
    #[track_caller]
    #[must_use]
    pub fn lock_view_for_object<L: ReadOnlyAccessList>(
        &self,
        view_desc: &ComponentViewDescriptor<L>,
        object_index: ObjectIndex,
    ) -> ComponentView<'_, L> {
        self.lock_view_for_object_of(view_desc, object_index)
    }

    /// [`Container::lock_view_for_object`] of any view descriptor, written
    /// ones too.
    #[track_caller]
    fn lock_view_for_object_of<L: AccessList>(
        &self,
        view_desc: &ComponentViewDescriptor<L>,
        object_index: ObjectIndex,
    ) -> ComponentView<'_, L> {
        assert_can_block_on_locks("locking a component view");
        let foreign = self.view_descriptor_if_foreign(view_desc);
        let view_desc = foreign.as_ref().unwrap_or(view_desc);
        let object_container_index = object_index.object_container_index;
        if object_container_index.container_id == self.0.id {
            let mask = view_desc
                .view_descriptors
                .iter()
                .filter(|(index, _)| *index == object_container_index)
                .fold(0, |mask, (_, desc)| mask | desc.mask());
            self.apply_queues([(object_container_index.position, mask)], true, None);
        }
        let _acquisition = ViewAcquisition::start();
        // A deadlock found halfway releases the locks taken so far.
        let _unwinding = NotifyIfUnwinding(&self.0.waiters);
        let plan = || {
            view_desc
                .view_descriptors
                .iter()
                .filter(|(index, _)| *index == object_container_index)
        };
        let needs = || needs_of(plan());
        let mode = self.blocking(&needs);

        let views = plan()
            .map(|(index, desc)| {
                self.lock_object_container(*index, desc, mode)
                    .expect("waiting for locks always gets them")
                    .into_view(&self.0.change_ticks)
            })
            .collect();
        self.view(views, view_desc, None)
    }

    /// A view of `views`, which holds all their locks by now. A view that
    /// writes a tracked component takes its tick now, so that its writes
    /// are stamped in lock order; any other view takes it lazily, when it is
    /// first asked for (see [`ChangeTick`](crate::ChangeTick)).
    fn view<'a, L: AccessList>(
        &'a self,
        views: Parts<'a, L>,
        view_desc: &ComponentViewDescriptor<L>,
        task: Option<&Task<'_>>,
    ) -> ComponentView<'a, L> {
        // Recorded before anything else can fail.
        let holding = task.and_then(|task| task.holder.as_ref()).map(|holder| {
            self.0.wait_graph.hold(
                holder.owner.clone(),
                needs_of(view_desc.view_descriptors.iter()),
                holder.waited,
            )
        });
        // Views that do not write a tracked component only need a tick if
        // asked for it, and then take it lazily: they hold their locks until
        // dropped, which is all the tick's order needs.
        let tick = view_desc
            .writes_tracked()
            .then(|| self.0.change_ticks.next(&Token::new()));
        ComponentView::new(
            views,
            view_desc.number_of_components(),
            tick,
            &self.0.change_ticks,
            &self.0.waiters,
            holding,
            self,
        )
    }

    /// Locks the part of a view in one object container. `None` only if
    /// `mode` is [`LockMode::Try`] and a lock is held.
    fn lock_object_container(
        &self,
        index: ObjectContainerIndex,
        desc: &ComponentViewDescriptorForObjectContainer,
        mode: LockMode<'_>,
    ) -> Option<LockedPart<'_>> {
        let container = &*self.0.object_containers[index.position];
        let token = &Token::new();
        let mode = mode.at(index.position);

        // Shared, so views do not block each other; held by the view, so the
        // objects stay where they are.
        let objects = __private::read(container.objects(token), mode, OBJECTS_LOCK)?;

        // Every view locks the components in the same order (ascending id),
        // so views waiting for each other cannot deadlock. Optional
        // components this object type does not have stay `None`.
        let accesses = desc.component_container_accesses();
        let mut guards: Guards = accesses.iter().map(|_| None).collect();
        for &position in desc.lock_order() {
            let (id, access) = accesses[position].expect("only present components are locked");
            let Some(guard) = container.lock_component(token, id, access, mode) else {
                #[cfg(test)]
                crate::lock_async::test_hooks::failed_halfway();
                return None;
            };
            *guards.get_mut(position).expect("one guard per component") = Some(guard);
        }

        Some(LockedPart {
            object_container: container,
            object_container_index: index,
            objects: Objects::Owned(objects),
            guards,
        })
    }

    /// Locks the parts of several views locked together in one object
    /// container: like [`Container::lock_object_container`], but every lock
    /// is taken once, and the views share the ones they all read. Returns
    /// the parts in the order of `descs`; `None` only if `mode` is
    /// [`LockMode::Try`] and a lock is held.
    ///
    /// # Panics
    ///
    /// If one of the views writes a component another one uses: they would
    /// alias it. Checked before the object type's locks are taken, so
    /// whether they are free does not matter.
    #[track_caller]
    fn lock_shared_object_container(
        &self,
        index: ObjectContainerIndex,
        descs: &[&ComponentViewDescriptorForObjectContainer],
        mode: LockMode<'_>,
    ) -> Option<Vec<LockedPart<'_>>> {
        let container = &*self.0.object_containers[index.position];
        let token = &Token::new();
        let mode = mode.at(index.position);

        // Every component the views use, once, with how many use it.
        let mut components: Vec<(ComponentContainerId, ComponentAccessType, usize)> = Vec::new();
        for &(id, access) in descs
            .iter()
            .flat_map(|desc| desc.component_container_accesses().iter().flatten())
        {
            match components.iter_mut().find(|(used, ..)| *used == id) {
                Some((_, used_access, users)) => {
                    assert!(
                        *used_access == ComponentAccessType::Immutable
                            && access == ComponentAccessType::Immutable,
                        "nalfecs: two of the views use the same component of `{}`, and one of \
                         them writes it: views locked together can share an object type only \
                         if no component of it is written by one and used by another",
                        container.type_name(),
                    );
                    *users += 1;
                }
                None => components.push((id, access, 1)),
            }
        }

        // Shared, like a single view's.
        let objects = Rc::new(__private::read(
            container.objects(token),
            mode,
            OBJECTS_LOCK,
        )?);

        // Locked in the order single views lock them: by ascending id. A
        // guard several views read is shared.
        components.sort_unstable_by_key(|&(id, ..)| id);
        let mut guards: Vec<(ComponentContainerId, Option<ComponentContainerGuard<'_>>)> =
            components
                .into_iter()
                .map(|(id, access, users)| {
                    let guard = container.lock_component(token, id, access, mode)?;
                    let guard = match guard {
                        ComponentContainerGuard::Immutable(guard) if users > 1 => {
                            ComponentContainerGuard::Shared(Rc::new(guard))
                        }
                        guard => guard,
                    };
                    Some((id, Some(guard)))
                })
                .collect::<Option<_>>()?;

        let parts = descs
            .iter()
            .map(|desc| {
                let view_guards: Guards<'_> = desc
                    .component_container_accesses()
                    .iter()
                    .map(|access| {
                        let &(id, _) = access.as_ref()?;
                        let (_, guard) = guards
                            .iter_mut()
                            .find(|(locked, _)| *locked == id)
                            .expect("every component used is locked");
                        Some(match guard {
                            Some(ComponentContainerGuard::Shared(shared)) => {
                                ComponentContainerGuard::Shared(Rc::clone(shared))
                            }
                            guard => guard.take().expect("a guard used once is taken once"),
                        })
                    })
                    .collect();
                LockedPart {
                    object_container: container,
                    object_container_index: index,
                    objects: Objects::Shared(Rc::clone(&objects)),
                    guards: view_guards,
                }
            })
            .collect();
        Some(parts)
    }

    /// Locks the parts of several views at once, in the order single views
    /// lock theirs: by ascending object type, then its positions, then its
    /// components by ascending id. An object type several views cover is
    /// locked once for all of them (see
    /// [`Container::lock_shared_object_container`]). Returns each view's
    /// parts, in its plan's order; `None` only if `mode` is
    /// [`LockMode::Try`] and a lock is held. Pending operations must have
    /// been tried before: nothing is applied while the locks are taken.
    ///
    /// # Panics
    ///
    /// If one of the views writes a component of an object type another one
    /// covers and uses that component too.
    #[track_caller]
    pub(crate) fn lock_parts_of_views<const K: usize>(
        &self,
        plans: [&[(
            ObjectContainerIndex,
            ComponentViewDescriptorForObjectContainer,
        )]; K],
        mode: LockMode<'_>,
    ) -> Option<[Vec<LockedPart<'_>>; K]> {
        let mut parts: [Vec<LockedPart<'_>>; K] = std::array::from_fn(|_| Vec::new());
        // Each plan lists its object types by ascending position.
        let mut next = [0usize; K];
        for position in 0..self.0.object_containers.len() {
            let mut covering: InlineVec<usize, K> = InlineVec::new();
            for view in 0..K {
                if plans[view]
                    .get(next[view])
                    .is_some_and(|(index, _)| index.position == position)
                {
                    covering.push(view);
                }
            }
            match *covering.as_slice() {
                [] => {}
                [view] => {
                    let (index, desc) = &plans[view][next[view]];
                    parts[view].push(self.lock_object_container(*index, desc, mode)?);
                }
                _ => {
                    let covering = covering.as_slice();
                    let index = plans[covering[0]][next[covering[0]]].0;
                    let descs: InlineVec<&ComponentViewDescriptorForObjectContainer, K> = covering
                        .iter()
                        .map(|&view| &plans[view][next[view]].1)
                        .collect();
                    let shared =
                        self.lock_shared_object_container(index, descs.as_slice(), mode)?;
                    for (&view, part) in covering.iter().zip(shared) {
                        parts[view].push(part);
                    }
                }
            }
            for &view in covering.as_slice() {
                next[view] += 1;
            }
        }
        Some(parts)
    }

    /// A view of the locked `parts` of `view_desc`'s plan: like
    /// [`Container::view`].
    pub(crate) fn view_of_parts<'a, L: AccessList>(
        &'a self,
        parts: Vec<LockedPart<'a>>,
        view_desc: &ComponentViewDescriptor<L>,
        task: Option<&Task<'_>>,
    ) -> ComponentView<'a, L> {
        let views = parts
            .into_iter()
            .map(|part| part.into_view(&self.0.change_ticks))
            .collect();
        self.view(views, view_desc, task)
    }

    /// Calls `f` with an iterator over every `T` component. The components are
    /// locked for reading while `f` runs. Allocates nothing if one object
    /// type has `T` components.
    ///
    /// # Panics
    ///
    /// Like [`Container::lock_view`]: if this thread already holds a view,
    /// or if waiting would deadlock with a task.
    #[track_caller]
    pub fn component_iter<T: Send + 'static, R>(
        &self,
        f: impl FnOnce(ComponentIter<'_, T>) -> R,
    ) -> R {
        let view_desc =
            self.view_descriptor_of::<(Read<T>, ())>(&[ComponentAccess::immutable::<T>()], None);
        let mut view = self.lock_view(&view_desc);
        let slices: Slices<&[T]> = view
            .object_container_views_mut()
            .map(|view| {
                let (_, (components, ())) = view.split();
                components.container().as_slice()
            })
            .collect();
        f(slices.as_slice().iter().copied().flatten())
    }

    /// Calls `f` with an iterator over every `T` component. The components are
    /// locked for writing while `f` runs.
    ///
    /// If `T` is marked `#[track_changes]` in an object type, every `T` of
    /// that object type is recorded as changed, whether `f` writes it or
    /// not: a `&mut T` does not tell. To record only the components really
    /// written, use `track mut` in [`container_iter!`](crate::container_iter).
    ///
    /// ```
    /// # use nalfecs::{ChangeTick, Container};
    /// pub struct Position(pub f32);
    ///
    /// #[nalfecs::object]
    /// pub struct Ball {
    ///     #[track_changes]
    ///     position: Position,
    /// }
    ///
    /// let container = Container::builder().with::<Ball>().build();
    /// container.add_later(Ball { position: Position(0.0) }).unwrap();
    /// let moved = container.view_descriptor(nalfecs::type_descriptors!(<changed Position>));
    /// let last_look = container.lock_view(&moved).change_tick();
    ///
    /// container.component_iter_mut::<Position, _>(|positions| {
    ///     positions.for_each(|position| position.0 += 1.0)
    /// });
    ///
    /// let mut view = container.lock_view(&moved).with_since(last_look);
    /// assert_eq!(nalfecs::container_iter!(<changed Position>, &mut view).count(), 1);
    /// ```
    ///
    /// # Panics
    ///
    /// Like [`Container::lock_view`]: if this thread already holds a view,
    /// or if waiting would deadlock with a task.
    #[track_caller]
    pub fn component_iter_mut<T: Send + 'static, R>(
        &self,
        f: impl FnOnce(ComponentIterMut<'_, T>) -> R,
    ) -> R {
        let view_desc =
            self.view_descriptor_of::<(Write<T>, ())>(&[ComponentAccess::mutable::<T>()], None);
        let mut view = self.lock_views(&view_desc);
        let slices: Vec<&mut [T]> = view
            .object_container_views_mut()
            .map(|view| {
                let (split, (components, ())) = view.split();
                split.all_changed(components)
            })
            .collect();
        f(slices.into_iter().flatten())
    }

    /// Calls `f` with the `T` component of the object at `index`, locked for
    /// reading while `f` runs, and returns what it returns. `None` if the
    /// object does not exist (anymore), has no `T`, or `index` was made by
    /// another `Container`. Only the object's object type is locked.
    ///
    /// For an occasional lookup. Every call locks and unlocks, so for many
    /// objects, lock a view once and use
    /// [`container_get!`](crate::container_get).
    ///
    /// ```
    /// # use nalfecs::Container;
    /// # pub struct Health(pub i32);
    /// # #[nalfecs::object]
    /// # pub struct Enemy { health: Health }
    /// let container = Container::builder().with::<Enemy>().build();
    /// let enemy = container.add_later(Enemy { health: Health(10) }).unwrap();
    ///
    /// container.component_mut::<Health, _>(enemy, |health| health.0 -= 3);
    /// assert_eq!(container.component::<Health, _>(enemy, |health| health.0), Some(7));
    /// ```
    ///
    /// # Panics
    ///
    /// Like [`Container::lock_view`]: if this thread already holds a view,
    /// or if waiting would deadlock with a task.
    #[track_caller]
    pub fn component<T: Send + 'static, R>(
        &self,
        index: ObjectIndex,
        f: impl FnOnce(&T) -> R,
    ) -> Option<R> {
        let position = self.position_of(index)?;
        let view_desc = self.view_descriptor_of::<(Read<T>, ())>(
            &[ComponentAccess::immutable::<T>()],
            Some(position),
        );
        let mut view = self.lock_view_for_object(&view_desc, index);
        let part = view.object_container_view_mut(index.object_container_index)?;
        let (split, (components, ())) = part.split();
        let position = split.position_of(index.object_index_in_object_container)?;
        Some(f(components.get(position)?.get()))
    }

    /// Like [`Container::component`], with the component locked for
    /// writing. A component marked `#[track_changes]` is recorded as
    /// changed, like through [`Mut::change`](crate::Mut::change).
    ///
    /// # Panics
    ///
    /// Like [`Container::lock_view`]: if this thread already holds a view,
    /// or if waiting would deadlock with a task.
    #[track_caller]
    pub fn component_mut<T: Send + 'static, R>(
        &self,
        index: ObjectIndex,
        f: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let position = self.position_of(index)?;
        let view_desc = self.view_descriptor_of::<(Write<T>, ())>(
            &[ComponentAccess::mutable::<T>()],
            Some(position),
        );
        let mut view = self.lock_view_for_object_of(&view_desc, index);
        let part = view.object_container_view_mut(index.object_container_index)?;
        let (split, (components, ())) = part.split();
        let position = split.position_of(index.object_index_in_object_container)?;
        let mut component = split.tracked(components).get_mut(position)?;
        Some(f(component.change()))
    }

    /// The position of the object type of `index`, if this container made
    /// it.
    /// Waiting for locks, `needs` being every lock to be taken (sorted, see
    /// [`merge`]).
    fn blocking<'a>(&'a self, needs: &'a dyn Fn() -> Vec<Need>) -> LockMode<'a> {
        LockMode::Wait(Blocking::new(&self.0.wait_graph, needs))
    }

    /// The deadlock detection's graph.
    pub(crate) fn wait_graph(&self) -> &WaitGraph {
        &self.0.wait_graph
    }

    fn position_of(&self, index: ObjectIndex) -> Option<usize> {
        let index = index.object_container_index;
        (index.container_id == self.0.id).then_some(index.position)
    }

    /// Queues the add of `object`, and returns the index it will have. The
    /// object is added when the queued operations of its object type are
    /// applied: by the next access of the object type (a view locked, or
    /// dropped), or by [`Container::apply_pending`].
    ///
    /// ```
    /// # pub struct Position(pub f32);
    /// #[nalfecs::object]
    /// pub struct Ball { position: Position }
    ///
    /// let container = nalfecs::Container::builder().with::<Ball>().build();
    /// let ball = container.add_later(Ball { position: Position(1.0) }).unwrap();
    /// assert_eq!(container.component::<Position, _>(ball, |position| position.0), Some(1.0));
    /// ```
    ///
    /// # Errors
    ///
    /// [`ObjectNotAdded`], with the object, if the container does not store
    /// `T` objects.
    pub fn add_later<T>(&self, object: T) -> Result<ObjectIndex, ObjectNotAdded<T>>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let Some((object_container_index, object_container)) = self.object_container_for::<T>()
        else {
            return Err(ObjectNotAdded::new(object));
        };
        let token = &Token::new();
        let index = object_container.indices(token).reserve(token);
        object_container
            .pending(token)
            .commit(token, [PendingOperation::Add(index, object)]);
        Ok(ObjectIndex::new(object_container_index, index))
    }

    /// Queues the removal of the object at `index`, like
    /// [`ObjectRef::remove_later`](crate::ObjectRef::remove_later) does for an
    /// object of a view. If anyone subscribes to the removals of its object
    /// type, it also tries to apply it right away, without waiting, so that
    /// they receive it as soon as the object type is free; otherwise the
    /// next access of the object type applies it. Nothing happens if there
    /// is no such object (any more), or if another `Container` made `index`.
    ///
    /// # Panics
    ///
    /// If it applies, and a destructor (of the removed components, or of
    /// another queued operation) or an `update_later` closure panics.
    #[track_caller]
    pub fn remove_later(&self, index: ObjectIndex) {
        let Some(object_container) = self.object_container_of(index) else {
            return;
        };
        let token = &Token::new();
        let position = index.object_container_index.position;
        let index = index.object_index_in_object_container;
        if object_container.is_in_use(token, index) {
            object_container.commit_view(
                token,
                &mut std::iter::empty(),
                &mut std::iter::once(index),
            );
            self.apply_removals_for_subscribers([position]);
        }
    }

    /// Locks views for writing in place, waiting for the locks like
    /// [`Container::lock_view`], and calls `f` with them: their component
    /// lists may write components (`mut A`, `track mut A`), which the
    /// macros then hand out as `&mut A` (or [`Mut`](crate::Mut)). The locks
    /// are released when `f` returns. Takes a view descriptor, or a tuple of
    /// them.
    ///
    /// For loops that write every object, where queuing each write
    /// ([`ComponentRef::set_later`](crate::ComponentRef::set_later)) would
    /// cost more than writing it in place.
    ///
    /// ```
    /// # use nalfecs::Container;
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { position: Position, velocity: Velocity }
    /// # let container = Container::builder().with::<Ball>().build();
    /// # container.add_later(Ball { position: Position(0.0), velocity: Velocity(2.0) }).unwrap();
    /// let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    /// container.write(&movement, |view| {
    ///     for (_ball, position, velocity) in nalfecs::container_iter!(<mut Position, Velocity>, view) {
    ///         position.0 += velocity.0;
    ///     }
    /// });
    /// # assert_eq!(container.component_iter::<Position, _>(|positions| positions.map(|p| p.0).sum::<f32>()), 2.0);
    /// ```
    ///
    /// # Panics
    ///
    /// Like [`Container::lock_view`], and if one of the views writes a
    /// component that another one uses in the same object type.
    #[track_caller]
    pub fn write<D: ViewDescriptors, R>(
        &self,
        view_descs: D,
        f: impl FnOnce(&mut D::Views<'_>) -> R,
    ) -> R {
        let mut views = self.lock_views(view_descs);
        f(&mut views)
    }

    /// Queues one update of every object of the object types `view_desc`
    /// covers: when their queued operations are applied, `update` is called
    /// for each object, with its index and its components, in the order of
    /// the descriptor's list: `&A` for a component it reads, and
    /// [`Mut<A>`](crate::Mut) for one it writes (`mut A`), `Option`s for
    /// optional ones.
    ///
    /// Writing through [`Mut::change`](crate::Mut::change) or
    /// [`Mut::set`](crate::Mut::set) records a change of a tracked
    /// component; [`Mut::set_if_changed`](crate::Mut::set_if_changed) only
    /// if the value is different. Components the closure does not write are
    /// not marked changed.
    ///
    /// The update applies to the objects that exist when it is applied, and
    /// sees their components as they are then, after the operations queued
    /// before it. It costs one allocation, whatever the number of objects,
    /// and runs like a loop over the components: the way to write every
    /// object of a type without waiting for its locks.
    ///
    /// ```
    /// # use nalfecs::Container;
    /// pub struct Position(pub f32);
    /// pub struct Velocity(pub f32);
    ///
    /// #[nalfecs::object]
    /// pub struct Ball { position: Position, velocity: Velocity }
    ///
    /// # let container = Container::builder().with::<Ball>().build();
    /// # container.add_later(Ball { position: Position(0.0), velocity: Velocity(2.0) }).unwrap();
    /// let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    /// container.update_all_later(&movement, |(_ball, mut position, velocity)| {
    ///     if velocity.0 != 0.0 {
    ///         position.change().0 += velocity.0;
    ///     }
    /// });
    /// # assert_eq!(container.component_iter::<Position, _>(|p| p.map(|p| p.0).sum::<f32>()), 2.0);
    /// ```
    ///
    /// The closure runs on whichever thread applies the queue, while the
    /// object type is locked for writing: it cannot look up other objects.
    /// Collect what it needs before, and move it in. Locking anything from
    /// it (a view, [`Container::write`], [`Container::component`], ...)
    /// would wait for itself, so it panics instead; queuing
    /// ([`Container::add_later`], [`Container::remove_later`],
    /// [`Container::update_all_later`]) works, and is applied after it. If
    /// it panics, the rest of its objects are skipped, and the panic is
    /// resumed once the locks are released, in the access applying it.
    pub fn update_all_later<L, F>(&self, view_desc: &ComponentViewDescriptor<L>, update: F)
    where
        L: crate::BulkList,
        F: for<'x> Fn(L::Item<'x>) + Send + Sync + 'static,
    {
        let foreign = self.view_descriptor_if_foreign(view_desc);
        let view_desc = foreign.as_ref().unwrap_or(view_desc);
        let update: Arc<dyn crate::BulkUpdate> = Arc::new(crate::bulk::Bulk::<L, F>::new(update));
        let token = &Token::new();
        for (index, desc) in view_desc.view_descriptors.iter() {
            // The components it writes and reads in this object type, so
            // that applying it locks only those, and only their readers wait.
            let (written, read) = desc.component_container_accesses().iter().flatten().fold(
                (0, 0),
                |(written, read), &(id, access)| match access {
                    ComponentAccessType::Mutable => (written | __private::component_bit(id), read),
                    ComponentAccessType::Immutable => {
                        (written, read | __private::component_bit(id))
                    }
                },
            );
            self.0.object_containers[index.position].commit_bulk(
                token,
                Arc::clone(&update),
                *index,
                written,
                read,
            );
        }
    }

    /// Applies every queued operation, waiting for the locks. Waiting in line,
    /// it cannot be starved by views that keep overlapping.
    ///
    /// # Panics
    ///
    /// - If this thread holds a view (see [`Container`]'s locking notes).
    /// - If waiting would deadlock with a task holding views across
    ///   `.await`s (see [`Container::lock_view_async`]).
    /// - If applying panics: a destructor of a removed component or a
    ///   replaced value, or an `update_later` closure. The operations of the
    ///   other object types are still applied first.
    #[track_caller]
    pub fn apply_pending(&self) {
        assert_can_block_on_locks("applying the pending operations");
        self.for_each_object_container(|position| {
            self.apply_pending_at(position, true)
                .expect("waiting for locks always gets them");
        });
    }

    /// Applies the queued operations of every object type that is free,
    /// without waiting. Fails if a view held any of the others; their
    /// operations stay queued.
    ///
    /// # Errors
    ///
    /// [`WouldBlock`] if a view held an object type that has operations to
    /// apply.
    ///
    /// # Panics
    ///
    /// Like [`Container::apply_pending`], except that holding a view is fine.
    pub fn try_apply_pending(&self) -> Result<(), WouldBlock> {
        let mut result = Ok(());
        self.for_each_object_container(|position| {
            if self.apply_pending_at(position, false).is_err() {
                result = Err(WouldBlock);
            }
        });
        result
    }

    /// How many queued operations wait to be applied to the `T` objects:
    /// each add and each remove counts as one, and so do the writes of each
    /// component a view committed.
    ///
    /// Adds wait for the next access of the object type, and everything
    /// waits while a view holds it (see
    /// [When operations are applied](crate#when-operations-are-applied)). A
    /// count that keeps growing means a view is held for too long.
    ///
    /// ```
    /// # use nalfecs::Container;
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { position: Position }
    /// # let container = Container::builder().with::<Ball>().build();
    /// let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    /// let view = container.lock_view(&positions);
    /// container.add_later(Ball { position: Position(0.0) }).unwrap();
    /// // The view holds the balls, so the add waits.
    /// assert_eq!(container.pending_operations::<Ball>().unwrap(), 1);
    ///
    /// drop(view);
    /// container.apply_pending();
    /// assert_eq!(container.pending_operations::<Ball>().unwrap(), 0);
    /// ```
    ///
    /// # Errors
    ///
    /// [`MissingContainerForObjectType`] if the container has no object
    /// container for `T`.
    pub fn pending_operations<T>(&self) -> Result<usize, MissingContainerForObjectType<T>>
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        let (_, container) = self
            .object_container_for::<T>()
            .ok_or_else(MissingContainerForObjectType::new)?;
        Ok(container.pending(&Token::new()).len(&Token::new()))
    }

    /// Subscribes to the objects removed from the object types `view_desc`
    /// covers (the ones a view of it would lock). Every removed object is
    /// handed to every subscriber, read-only, and dropped once the last one
    /// drops it. Read the returned receiver regularly: its queue is
    /// unbounded, and keeps the objects alive until then.
    ///
    /// A descriptor that covers no object type (none has all its
    /// non-optional components) receives nothing:
    /// [`RemovalReceiver::recv`](crate::RemovalReceiver::recv) returns `None`
    /// right away.
    ///
    /// Only removals applied after subscribing are received; the objects left
    /// when the `Container` is dropped are not.
    ///
    /// ```
    /// # use nalfecs::Container;
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { position: Position }
    /// # let container = Container::builder().with::<Ball>().build();
    /// let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    /// let removals = container.subscribe_to_removals(&positions);
    ///
    /// let ball = container.add_later(Ball { position: Position(1.0) }).unwrap();
    /// container.remove_later(ball);
    ///
    /// for removed in removals.drain() {
    ///     assert_eq!(removed.index(), ball);
    ///     assert_eq!(removed.component::<Position>().unwrap().0, 1.0);
    /// }
    /// ```
    ///
    /// `view_desc` must only read its components (removed objects can only
    /// be read): one that writes is a compile error.
    #[must_use]
    pub fn subscribe_to_removals<L: ReadOnlyAccessList>(
        &self,
        view_desc: &ComponentViewDescriptor<L>,
    ) -> RemovalReceiver {
        let foreign = self.view_descriptor_if_foreign(view_desc);
        let view_desc = foreign.as_ref().unwrap_or(view_desc);

        let queue = Queue::new();
        for position in view_desc.positions() {
            self.0.removal_subscribers[position].subscribe(&queue);
        }
        if view_desc.view_descriptors.is_empty() {
            // It covers no object type, and the object types are fixed:
            // nothing will ever come.
            queue.close();
        }
        RemovalReceiver::new(queue)
    }

    /// Tries to apply the committed operations of the object containers at
    /// Applies the queued operations of the object types at `positions`,
    /// before a view of them is locked: not while it takes its locks, so
    /// the destructors of removed components and replaced values do not run
    /// under the new view's locks. A view does not start while operations
    /// are queued that add or remove objects of an object type it covers,
    /// or write a component it locks (`mask`, see
    /// `docs/design/deferred-writes.md`):
    ///
    /// - Waiting (`wait`), it applies them, waiting for the locks. The
    ///   thread holds no view (checked by the callers), and a waiting writer
    ///   goes first, so this gets through.
    /// - Trying, it applies what it can, and returns `false` if a queue is
    ///   left that the view has to wait for. A task waits for the batch it
    ///   found, not for those queued after: once operations of a queue it
    ///   waited for were applied, it no longer waits for that queue.
    #[track_caller]
    pub(crate) fn apply_queues(
        &self,
        parts: impl IntoIterator<Item = (usize, u64)>,
        wait: bool,
        task: Option<&Task<'_>>,
    ) -> bool {
        let token = &Token::new();
        for (position, mask) in parts {
            let object_container = &self.0.object_containers[position];
            // Only what changes the components the view locks (`mask`), or
            // adds or removes objects, keeps it waiting.
            if !object_container.has_pending(token)
                || !object_container.pending_summary(token).blocks(mask)
            {
                continue;
            }
            if wait {
                self.apply_pending_at(position, true)
                    .expect("waiting for locks always gets them");
            } else if self.apply_pending_at(position, false).is_err() {
                let applied = object_container.applied_batches(token);
                match task {
                    Some(task) if task.deferral.waited_through(position, applied) => {}
                    Some(task) => {
                        task.deferral.wait_for(position, applied);
                        return false;
                    }
                    None => return false,
                }
            }
        }
        true
    }

    /// Tries to apply the queued operations of the object types at
    /// `positions`, which removals were queued on, if anyone subscribes to
    /// their removals: so that they receive them as soon as possible.
    /// Without subscribers, removals are only seen by accesses, which apply
    /// them first.
    ///
    /// # Panics
    ///
    /// If applying panics: a destructor of a removed component or a
    /// replaced value, or an `update_later` closure.
    #[track_caller]
    pub(crate) fn apply_removals_for_subscribers(
        &self,
        positions: impl IntoIterator<Item = usize>,
    ) {
        // Queued from an update's closure: applied after it, by the next
        // access, as it cannot be applied while the closure runs.
        if crate::lock_tracking::applying() {
            return;
        }
        for position in positions {
            if self.0.removal_subscribers[position].has_subscribers() {
                let _ = self.apply_pending_at(position, false);
            }
        }
    }

    /// What applying the operations queued on the object type at
    /// `position` now takes.
    pub(crate) fn apply_needs(&self, position: usize) -> Vec<Need> {
        let plan = self.0.object_containers[position].pending_summary(&Token::new());
        self.needs_of_plan(position, plan)
    }

    /// The locks applying operations that change `plan` takes, in the
    /// object type at `position`: every one of them, for writing, if they
    /// add or remove objects; otherwise the object positions for reading,
    /// and the components they write and read.
    fn needs_of_plan(&self, position: usize, plan: __private::QueueSummary) -> Vec<Need> {
        let components = self.0.component_type_ids[position].len() as u16;
        let objects = (
            LockKey {
                position,
                lock: OBJECTS_LOCK,
            },
            if plan.structural {
                ComponentAccessType::Mutable
            } else {
                ComponentAccessType::Immutable
            },
        );
        std::iter::once(objects)
            .chain((0..components).filter_map(|id| {
                let bit = __private::component_bit(id);
                let access = if plan.structural || plan.written & bit != 0 {
                    ComponentAccessType::Mutable
                } else if plan.read & bit != 0 {
                    ComponentAccessType::Immutable
                } else {
                    return None;
                };
                Some((
                    LockKey {
                        position,
                        lock: component_lock(id),
                    },
                    access,
                ))
            }))
            .collect()
    }

    /// Applies the queued operations of the object type at `position`
    /// (all of them, or the writes the locks of what they change cover, see
    /// [`ObjectContainer::apply_pending`]), waiting for the locks if `wait`,
    /// and publishing removed objects to their subscribers.
    pub(crate) fn apply_pending_at(&self, position: usize, wait: bool) -> Result<(), WouldBlock> {
        let token = &Token::new();
        let object_container = &self.0.object_containers[position];
        // One snapshot: the locks registered for the deadlock detection are
        // the ones taken.
        let plan = object_container.pending_summary(token);
        let needs = || self.needs_of_plan(position, plan);
        let mode = if wait {
            self.blocking(&needs)
        } else {
            LockMode::Try
        }
        .at(position);
        let apply = || {
            object_container.apply_pending(
                token,
                mode,
                &self.0.change_ticks,
                &self.0.removal_subscribers[position],
                &self.0.waiters.tries,
                plan,
            )
        };
        match catch_unwind(AssertUnwindSafe(apply)) {
            // It held every lock of the object type, released by now.
            Ok(Ok(true)) => {
                self.0.waiters.notify();
                Ok(())
            }
            Ok(Ok(false)) => Ok(()),
            Ok(Err(WouldBlock)) => Err(WouldBlock),
            // A destructor of a removed component panicked, after the locks
            // were released: the waiting tasks must still try again.
            Err(panic) => {
                self.0.waiters.notify();
                resume_unwind(panic)
            }
        }
    }

    /// Runs `f` with the position of every object container, even if it
    /// panics for one (when the destructor of a removed component panics):
    /// the first panic is resumed once all of them are done, so the other
    /// object types' queued operations are still applied.
    fn for_each_object_container(&self, mut f: impl FnMut(usize)) {
        let mut first_panic = None;
        for position in 0..self.0.object_containers.len() {
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| f(position))) {
                first_panic.get_or_insert(panic);
            }
        }
        if let Some(panic) = first_panic {
            resume_unwind(panic);
        }
    }
}

/// Lists the object containers, by type.
impl std::fmt::Debug for Container {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let object_containers: Vec<&str> = self
            .0
            .object_containers
            .iter()
            .map(|container| container.type_name())
            .collect();
        f.debug_struct("Container")
            .field("object_containers", &object_containers)
            .finish_non_exhaustive()
    }
}

/// Every lock a view of `plan` takes, sorted (see [`merge`]): the object
/// positions of each object type, for reading, and its components.
pub(crate) fn needs_of<'p>(
    plan: impl IntoIterator<
        Item = &'p (
            ObjectContainerIndex,
            ComponentViewDescriptorForObjectContainer,
        ),
    >,
) -> Vec<Need> {
    let mut needs = Vec::new();
    for (index, desc) in plan {
        let position = index.position;
        needs.push((
            LockKey {
                position,
                lock: OBJECTS_LOCK,
            },
            ComponentAccessType::Immutable,
        ));
        needs.extend(
            desc.component_container_accesses()
                .iter()
                .flatten()
                .map(|&(id, access)| {
                    (
                        LockKey {
                            position,
                            lock: component_lock(id),
                        },
                        access,
                    )
                }),
        );
    }
    merge(needs)
}

fn as_any(container: &dyn ObjectContainer) -> &dyn Any {
    container
}

/// Builds a [`Container`]: see [`Container::builder`].
#[must_use]
pub struct ContainerBuilder {
    object_containers: Vec<Box<dyn ObjectContainer>>,
}

impl std::fmt::Debug for ContainerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let object_containers: Vec<&str> = self
            .object_containers
            .iter()
            .map(|container| container.type_name())
            .collect();
        f.debug_struct("ContainerBuilder")
            .field("object_containers", &object_containers)
            .finish()
    }
}

impl ContainerBuilder {
    /// Also stores `T` objects, in a new object container.
    pub fn with<T>(mut self) -> Self
    where
        T: Object + 'static,
        T::Container: Default,
    {
        self.object_containers
            .push(Box::new(T::Container::default()));
        self
    }

    /// The container.
    ///
    /// # Panics
    ///
    /// Like [`Container::new`]: if an object type is given twice, or a
    /// generic object has two components of the same type.
    #[track_caller]
    pub fn build(self) -> Container {
        Container::new(self.object_containers)
    }
}
