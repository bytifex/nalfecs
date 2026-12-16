use std::{
    any::{Any, TypeId},
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    rc::Rc,
    sync::Arc,
};

use crate::{
    __private::{self, ChangeTicks, ComponentAccessType, LockMode, RemovalSubscribers, Token},
    ComponentIter, ComponentIterMut, ComponentList, ComponentView, ComponentViewDescriptor,
    Deferred, MissingContainerForObjectType, Object, ObjectContainer, ObjectContainerFor,
    ObjectContainerIndex, ObjectIndex, Read, ViewDescriptors, WouldBlock, Write,
    component_access::ComponentAccess,
    component_iter::Slices,
    component_list::{AccessList, ReadOnlyAccessList},
    component_view::Parts,
    component_view_descriptor::Plan,
    component_view_descriptor_for_object_container::{
        ComponentContainerId, ComponentViewDescriptorForObjectContainer,
    },
    deadlock::{Blocking, Holder, LockKey, Need, OBJECTS_LOCK, WaitGraph, component_lock, merge},
    inline_vec::InlineVec,
    lock_async::{LockView, NotifyIfUnwinding, Waiters},
    lock_tracking::{ViewAcquisition, assert_can_block_on_locks},
    object_container_index::ContainerId,
    object_container_view::{ComponentContainerGuard, Guards, LockedPart, Objects},
    removal::{Queue, RemovalReceiver},
};

/// # Adding and removing objects
///
/// Only inside a [`Container::deferred`] or [`Container::deferred_async`]
/// scope: the [`Deferred`] handle queues adds and removes, and they are
/// committed when the scope ends. There is no other way, so queued operations
/// cannot be forgotten.
///
/// Committed operations are applied as soon as their object type is free.
/// The end of the scope tries right away; if a view holds the object type,
/// every later access to it (locking a view of it, ending another scope that
/// changes it) tries again, until one succeeds. Applying never waits for a lock, except in
/// [`Container::apply_pending`].
///
/// # Locking
///
/// Views ([`Container::lock_view`], [`Container::component_iter`], ...) and
/// [`Container::apply_pending`] wait for the component locks they need,
/// blocking the thread. Never do either while the same thread holds a view:
/// that can deadlock, so it panics instead (in every build). To hold several
/// views, lock them together: [`Container::lock_view`] takes a tuple of view
/// descriptors. Ending a scope, queuing with [`Deferred`] and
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

    /// The object container at `position`, which stores `T` objects.
    pub(crate) fn object_container_at_for<T>(&self, position: usize) -> &T::Container
    where
        T: Object + 'static,
        T::Container: ObjectContainerFor<T>,
    {
        as_any(self.object_container_at(position))
            .downcast_ref::<T::Container>()
            .expect("the object container at this position stores `T`")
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

    /// Locks the component containers of every object container matching
    /// `view_desc`, waiting for them if needed, and returns the view. The
    /// locks are held until the view is dropped. Operations committed by
    /// deferred scopes are applied first, if their object containers are
    /// free.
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
    /// Views may cover the same object types, as long as no view writes a
    /// component that another one uses in the same object type: they then
    /// share the locks they both take. Views of different object types may
    /// name the same component types, like `Position` here: those are
    /// different components.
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
    /// container.deferred(|deferred| {
    ///     let enemy = deferred.add(Enemy { position: Position(5.0), health: Health(10) }).unwrap();
    ///     deferred.add(Arrow { position: Position(5.0), target: Target(enemy) }).unwrap();
    /// });
    ///
    /// let arrows = container.view_descriptor(nalfecs::type_descriptors!(<Position, Target>));
    /// let enemies = container.view_descriptor(nalfecs::type_descriptors!(<Position, mut Health>));
    /// // Iterating the arrows while looking up their targets.
    /// let (mut arrows, mut enemies) = container.lock_view((&arrows, &enemies));
    /// for (_arrow, position, target) in nalfecs::container_iter!(<Position, Target>, &mut arrows) {
    ///     if let Some((enemy_position, health)) =
    ///         nalfecs::container_get!(<Position, mut Health>, &mut enemies, target.0)
    ///     {
    ///         if enemy_position.0 == position.0 {
    ///             health.0 -= 3;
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
    /// container.deferred(|deferred| {
    ///     for x in [0.0, 1.0, 5.0] {
    ///         deferred.add(Unit { position: Position(x) }).unwrap();
    ///     }
    /// });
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
    /// - If one of the views writes a component that another one uses in
    ///   the same object type.
    /// - If the destructor of a component removed by a committed operation
    ///   panics.
    #[track_caller]
    #[must_use]
    pub fn lock_view<D: ViewDescriptors>(&self, view_descs: D) -> D::Views<'_> {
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
        holder: Option<&Holder>,
    ) -> Option<ComponentView<'_, L>> {
        let foreign = self.view_descriptor_if_foreign(view_desc);
        let view_desc = foreign.as_ref().unwrap_or(view_desc);
        self.try_apply_pending_of(view_desc.positions());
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
        Some(self.view(views, view_desc, holder))
    }

    /// Like [`Container::lock_view`], but fails instead of waiting for a
    /// lock. Can be called while holding another view. Takes a view
    /// descriptor, or a tuple of them, like [`Container::lock_view`].
    ///
    /// Committed operations are applied first, like for
    /// [`Container::lock_view`]; if this thread holds another view, the
    /// destructors of the components they remove run while it is held.
    ///
    /// # Errors
    ///
    /// [`WouldBlock`] if a lock the views need is held, by another thread or
    /// by a view of this one, or if a thread is waiting to write it (a
    /// waiting writer goes first).
    ///
    /// # Panics
    ///
    /// - If one of the views writes a component that another one uses in
    ///   the same object type.
    /// - If the destructor of a component removed by a committed operation
    ///   panics.
    #[track_caller]
    pub fn try_lock_view<D: ViewDescriptors>(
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
    /// # container.deferred(|deferred| {
    /// #     deferred.add(Ball { position: Position(0.0), velocity: Velocity(1.0) }).unwrap();
    /// # });
    /// let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    /// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
    /// let mut view = container.lock_view_async(&movement).await;
    /// for (_index, position, velocity) in nalfecs::container_iter!(<mut Position, Velocity>, &mut view) {
    ///     position.0 += velocity.0;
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
    pub fn lock_view_async<D: ViewDescriptors>(&self, view_descs: D) -> LockView<'_, D> {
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
    pub fn lock_view_for_object<L: AccessList>(
        &self,
        view_desc: &ComponentViewDescriptor<L>,
        object_index: ObjectIndex,
    ) -> ComponentView<'_, L> {
        assert_can_block_on_locks("locking a component view");
        let foreign = self.view_descriptor_if_foreign(view_desc);
        let view_desc = foreign.as_ref().unwrap_or(view_desc);
        let object_container_index = object_index.object_container_index;
        if object_container_index.container_id == self.0.id {
            self.try_apply_pending_of([object_container_index.position]);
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
        holder: Option<&Holder>,
    ) -> ComponentView<'a, L> {
        // Recorded before anything else can fail.
        let holding = holder.map(|holder| {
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
        holder: Option<&Holder>,
    ) -> ComponentView<'a, L> {
        let views = parts
            .into_iter()
            .map(|part| part.into_view(&self.0.change_ticks))
            .collect();
        self.view(views, view_desc, holder)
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
    pub fn component_iter<T: 'static, R>(&self, f: impl FnOnce(ComponentIter<'_, T>) -> R) -> R {
        let view_desc =
            self.view_descriptor_of::<(Read<T>, ())>(&[ComponentAccess::immutable::<T>()], None);
        let mut view = self.lock_view(&view_desc);
        let slices: Slices<&[T]> = view
            .object_container_views_mut()
            .map(|view| {
                let (_, (components, ())) = view.split();
                components.as_slice()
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
    /// container.deferred(|deferred| {
    ///     deferred.add(Ball { position: Position(0.0) }).unwrap();
    /// });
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
    pub fn component_iter_mut<T: 'static, R>(
        &self,
        f: impl FnOnce(ComponentIterMut<'_, T>) -> R,
    ) -> R {
        let view_desc =
            self.view_descriptor_of::<(Write<T>, ())>(&[ComponentAccess::mutable::<T>()], None);
        let mut view = self.lock_view(&view_desc);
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
    /// let enemy = container.deferred(|deferred| deferred.add(Enemy { health: Health(10) }).unwrap());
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
    pub fn component<T: 'static, R>(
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
        Some(f(components.get(position)?))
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
    pub fn component_mut<T: 'static, R>(
        &self,
        index: ObjectIndex,
        f: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let position = self.position_of(index)?;
        let view_desc = self.view_descriptor_of::<(Write<T>, ())>(
            &[ComponentAccess::mutable::<T>()],
            Some(position),
        );
        let mut view = self.lock_view_for_object(&view_desc, index);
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

    /// Runs `f` with a [`Deferred`] handle for adding and removing objects,
    /// then commits everything it queued and tries to apply it. Returns what
    /// `f` returns. Never waits for a component lock.
    ///
    /// ```
    /// # pub struct Pos(pub f32);
    /// # pub struct Vel(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { pos: Pos, vel: Vel }
    /// # let container = nalfecs::Container::builder().with::<Ball>().build();
    /// container.deferred(|deferred| {
    ///     deferred.add(Ball { pos: Pos(-1.0), vel: Vel(0.0) }).unwrap();
    ///     deferred.add(Ball { pos: Pos(1.0), vel: Vel(0.0) }).unwrap();
    /// });
    ///
    /// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos, mut Vel>));
    /// container.deferred(|deferred| {
    ///     let mut view = container.lock_view(&view_desc);
    ///     for (index, pos, vel) in nalfecs::container_iter!(<Pos, mut Vel>, &mut view) {
    ///         vel.0 += 1.0;
    ///         if pos.0 < 0.0 {
    ///             deferred.remove(index);
    ///         }
    ///     }
    /// }); // the removal is applied here: the view is dropped
    /// # assert_eq!(container.component_iter::<Pos, _>(|iter| iter.count()), 1);
    /// ```
    ///
    /// When the scope ends, its operations are appended to those committed
    /// before, and every object type it changed is applied, with the
    /// operations other scopes committed to it, if it is free. If a view (of
    /// any thread, this one included) holds an object type, its operations
    /// stay committed, and the next access to it that finds it free applies
    /// them: locking a view of it, ending another scope that changes it, or
    /// [`Container::try_apply_pending`]. A view never sees part of a scope's
    /// operations on one object type; it sees all of them or none.
    /// [`Container::apply_pending`] waits until everything is applied.
    ///
    /// The operations are applied one object type at a time, so a view
    /// spanning several object types can see the changes to one type before
    /// those to another (for example an object replaced by an object of
    /// another type briefly appearing twice, or not at all).
    ///
    /// Scopes can be nested; each commits its own operations when it ends.
    /// Scopes on different threads commit in the order they end. If `f`
    /// panics, its operations are still committed.
    ///
    /// # Panics
    ///
    /// If the destructor of a removed component panics. The operations of the
    /// other object types are still applied first.
    #[track_caller]
    pub fn deferred<R>(&self, f: impl FnOnce(&Deferred<'_>) -> R) -> R {
        let deferred = Deferred::new(self);
        let result = f(&deferred);
        deferred.end();
        result
    }

    /// Like [`Container::deferred`], for async code. Ending the scope never
    /// waits for a lock, so it never blocks the executor.
    ///
    /// ```
    /// # use nalfecs::Container;
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { position: Position }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// let container = Container::builder().with::<Ball>().build();
    ///
    /// // Tasks on any thread can add (and remove) objects at the same time.
    /// let tasks: Vec<_> = (0..4)
    ///     .map(|task| {
    ///         let container = container.clone();
    ///         tokio::spawn(async move {
    ///             container
    ///                 .deferred_async(async |deferred| {
    ///                     deferred.add(Ball { position: Position(task as f32) }).unwrap();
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
    /// In async code, lock views with [`Container::lock_view_async`], which
    /// waits for the locks by yielding to the executor.
    /// [`Container::lock_view`] (and every other call that waits for locks)
    /// would block the thread, and panics if a task holds a view on it, as
    /// can happen on a single-threaded executor and on the web: waiting
    /// would block the only thread that view can be dropped on.
    ///
    /// If the returned future is dropped before it completes (for example a
    /// cancelled task), the operations queued so far are still committed. If
    /// it is leaked instead (with `std::mem::forget`), they are lost.
    ///
    /// # Panics
    ///
    /// Like [`Container::deferred`].
    pub async fn deferred_async<R>(&self, f: impl AsyncFnOnce(&Deferred<'_>) -> R) -> R {
        let deferred = Deferred::new(self);
        let result = f(&deferred).await;
        deferred.end();
        result
    }

    /// Applies every operation committed by deferred scopes, waiting for the
    /// locks. Waiting in line, it cannot be starved by views that keep
    /// overlapping, unlike the tries of the other accesses.
    ///
    /// # Panics
    ///
    /// - If this thread holds a view (see [`Container`]'s locking notes).
    /// - If waiting would deadlock with a task holding views across
    ///   `.await`s (see [`Container::lock_view_async`]).
    /// - If the destructor of a removed component panics. The operations of
    ///   the other object types are still applied first.
    #[track_caller]
    pub fn apply_pending(&self) {
        assert_can_block_on_locks("applying the pending operations");
        self.for_each_object_container(|position| {
            // Every lock of the object type, for writing.
            let needs = || {
                let components = self.0.component_type_ids[position].len() as u16;
                std::iter::once(OBJECTS_LOCK)
                    .chain((0..components).map(component_lock))
                    .map(|lock| (LockKey { position, lock }, ComponentAccessType::Mutable))
                    .collect()
            };
            self.apply_pending_at(position, self.blocking(&needs))
                .expect("waiting for locks always gets them");
        });
    }

    /// Applies the operations committed by deferred scopes to every object
    /// type that is free, without waiting. Fails if a view held any of the
    /// others; their operations stay committed.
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
            if self.apply_pending_at(position, LockMode::Try).is_err() {
                result = Err(WouldBlock);
            }
        });
        result
    }

    /// How many operations committed by deferred scopes wait to be applied
    /// to the `T` objects: each add and each remove counts as one.
    ///
    /// They wait while a view holds the object type (see
    /// [Concurrency](crate#concurrency)). A count that keeps growing means a
    /// view is held for too long.
    ///
    /// ```
    /// # use nalfecs::Container;
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { position: Position }
    /// # let container = Container::builder().with::<Ball>().build();
    /// let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    /// let view = container.lock_view(&positions);
    /// container.deferred(|deferred| {
    ///     deferred.add(Ball { position: Position(0.0) }).unwrap();
    /// });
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
    /// Only removals applied after subscribing are received. Objects whose
    /// removal was applied before their add (so no view ever saw them), and
    /// the objects left when the `Container` is dropped, are not.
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
    /// let ball = container.deferred(|deferred| deferred.add(Ball { position: Position(1.0) }).unwrap());
    /// container.deferred(|deferred| {
    ///     deferred.remove(ball);
    /// });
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
    /// `positions`, before a view of them is locked: not while it takes its
    /// locks, so the destructors of the removed components do not run under
    /// the new view's locks (nor under any lock, for [`Container::lock_view`],
    /// which this thread calls holding no view), and the detection of
    /// deadlocks is on for them.
    /// The operations of an object container that is not free stay
    /// committed; a later access applies them.
    #[track_caller]
    pub(crate) fn try_apply_pending_of(&self, positions: impl IntoIterator<Item = usize>) {
        for position in positions {
            let _ = self.apply_pending_at(position, LockMode::Try);
        }
    }

    /// Applies the committed operations of the object container at
    /// `position`, publishing its removed objects to their subscribers.
    pub(crate) fn apply_pending_at(
        &self,
        position: usize,
        mode: LockMode<'_>,
    ) -> Result<(), WouldBlock> {
        let mode = mode.at(position);
        let apply = || {
            self.0.object_containers[position].apply_pending(
                &Token::new(),
                mode,
                &self.0.change_ticks,
                &self.0.removal_subscribers[position],
                &self.0.waiters.tries,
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
