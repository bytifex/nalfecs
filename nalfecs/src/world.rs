use std::any::Any;

use parking_lot::{MappedRwLockWriteGuard, RwLockReadGuard};

use crate::{
    __private::{
        self, ComponentAccessType, ComponentContainerGuard, LockMode, ObjectPositions, Token,
    },
    ComponentView, ComponentViewDescriptor, Container, ObjectContainerView,
    component_list::AccessList,
    component_view::Parts,
    inline_vec::InlineVec,
    lock_tracking::{HeldView, assert_can_block_on_locks},
    object_container_view::{Guards, Positions},
};

/// Exclusive access to everything a [`Container`] stores, for the length of
/// a [`Container::with_world`] call: every lock of every object type is
/// held, so views made from it ([`World::view`]) take no lock at all.
///
/// Use it where one thread does many short accesses: making a view of it
/// costs no lock and, for a view of up to 4 components, no allocation, so
/// a view per lookup is cheap. Ordinary views ([`Container::lock_view`])
/// lock only what they need, so they can run in parallel; while a `World`
/// exists, they wait for it.
pub struct World<'c> {
    container: &'c Container,
    parts: Vec<WorldPart<'c>>,
    /// Locking a view while the world holds every lock would deadlock.
    _held: HeldView,
}

/// The locks of one object type, held by a [`World`].
struct WorldPart<'c> {
    positions: RwLockReadGuard<'c, ObjectPositions>,
    /// Every component container, in field order, locked for writing.
    components: Vec<MappedRwLockWriteGuard<'c, dyn Any>>,
}

impl Container {
    /// Locks everything the container stores, for one thread, and calls `f`
    /// with a [`World`]: views of it take no lock. Operations committed by
    /// deferred scopes are applied first. Returns what `f` returns.
    ///
    /// Every lock is taken in the order views take them, so this waits for
    /// the views of other threads, and they wait for it, without deadlock.
    /// Adding and removing objects in deferred scopes still works: the
    /// operations stay committed until the world is released.
    ///
    /// ```
    /// # use nalfecs::{Container, ObjectContainer};
    /// # pub struct Position(pub f32);
    /// # pub struct Velocity(pub f32);
    /// # #[nalfecs::object(container_name = "BallContainer")]
    /// # pub struct Ball { position: Position, velocity: Velocity }
    /// # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
    /// let balls: Vec<_> = container.deferred(|deferred| {
    ///     (0..10)
    ///         .map(|i| deferred.add(Ball { position: Position(i as f32), velocity: Velocity(1.0) }).unwrap())
    ///         .collect()
    /// });
    /// let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    ///
    /// container.with_world(|world| {
    ///     // A view per lookup costs no lock.
    ///     for &ball in &balls {
    ///         let mut view = world.view(&movement);
    ///         let (position, velocity) =
    ///             nalfecs::container_get!(<mut Position, Velocity>, &mut view, ball).unwrap();
    ///         position.0 += velocity.0;
    ///     }
    /// });
    /// # assert_eq!(container.component_iter::<Position, _>(|positions| positions.map(|p| p.0).sum::<f32>()), 55.0);
    /// ```
    ///
    /// # Panics
    ///
    /// - If this thread holds a view (see [`Container`]'s locking notes).
    /// - If the destructor of a component removed by a committed operation
    ///   panics.
    #[track_caller]
    pub fn with_world<R>(&self, f: impl FnOnce(&mut World<'_>) -> R) -> R {
        assert_can_block_on_locks("locking the whole container");
        self.apply_pending();

        let token = &Token::new();
        let parts = (0..self.object_container_count())
            .map(|position| {
                let container = self.object_container_at(position);
                // In the order views lock them: the positions, then the
                // components by ascending id.
                let positions = __private::read(container.objects(token), LockMode::Wait)
                    .expect("waiting for locks always gets them");
                let components = (0..self.component_count(position))
                    .map(|id| {
                        let id = u16::try_from(id).expect("component ids are u16");
                        match container.lock_component(
                            token,
                            id,
                            ComponentAccessType::Mutable,
                            LockMode::Wait,
                        ) {
                            Some(ComponentContainerGuard::Mutable(guard)) => guard,
                            _ => unreachable!("waiting for a write lock gets one"),
                        }
                    })
                    .collect();
                WorldPart {
                    positions,
                    components,
                }
            })
            .collect();
        let mut world = World {
            container: self,
            parts,
            _held: HeldView::new(),
        };
        f(&mut world)
    }
}

impl World<'_> {
    /// A view of `view_desc`, as [`Container::lock_view`] makes, but taking
    /// no lock: the world holds them all. Make one per lookup if that is
    /// convenient; it allocates nothing for a view of one object type with up
    /// to 4 components.
    #[inline]
    pub fn view<L: AccessList>(
        &mut self,
        view_desc: &ComponentViewDescriptor<L>,
    ) -> ComponentView<'_, L> {
        let foreign = self.container.view_descriptor_if_foreign(view_desc);
        let view_desc = foreign.as_ref().unwrap_or(view_desc);
        let change_ticks = self.container.change_ticks();

        let mut views: Parts<'_, L> = InlineVec::new();
        // The plan lists the object types by ascending position.
        let mut covered = view_desc.view_descriptors.iter().peekable();
        for (position, part) in self.parts.iter_mut().enumerate() {
            let Some((index, desc)) = covered.next_if(|(index, _)| index.position == position)
            else {
                continue;
            };
            // One slot per component of the view, filled in one pass over
            // the component containers: a disjoint borrow of each.
            let accesses = desc.component_container_accesses();
            let mut guards: Guards<'_> = accesses.iter().map(|_| None).collect();
            for (id, container) in part.components.iter_mut().enumerate() {
                let Some(slot) = accesses
                    .iter()
                    .position(|access| access.is_some_and(|(wanted, _)| usize::from(wanted) == id))
                else {
                    continue;
                };
                let (_, access) = accesses[slot].expect("found above");
                let container: &mut dyn Any = &mut **container;
                *guards.get_mut(slot).expect("one slot per component") = Some(match access {
                    ComponentAccessType::Immutable => {
                        ComponentContainerGuard::ReadThroughWorld(container)
                    }
                    ComponentAccessType::Mutable => {
                        ComponentContainerGuard::WrittenThroughWorld(container)
                    }
                });
            }
            views.push(Some(ObjectContainerView::new(
                *index,
                Positions::ThroughWorld(&part.positions),
                guards,
                change_ticks,
            )));
        }

        // Like `Container::lock_view`: a view writing a tracked component
        // takes its tick now, any other lazily.
        let tick = view_desc
            .writes_tracked()
            .then(|| change_ticks.next(&Token::new()));
        ComponentView::new(views, view_desc.number_of_components(), tick, change_ticks)
    }
}
