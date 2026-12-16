//! Structure-of-arrays storage for game objects, built for concurrent
//! access.
//!
//! Mark a struct with [`#[nalfecs::object]`](macro@object) and each of its fields
//! becomes a *component*: instead of storing whole objects, nalfecs stores
//! every component type in its own dense array. Systems lock just the
//! components they need, and many threads read them at the same time.
//! Views only read: writes are queued on the components they change, and
//! applied between two accesses.
//!
//! # Example
//!
//! ```
//! use nalfecs::Container;
//!
//! pub struct Position(pub f32);
//! pub struct Velocity(pub f32);
//!
//! // Generates `BallContainer`, which stores the components of `Ball`s.
//! #[nalfecs::object]
//! pub struct Ball {
//!     position: Position,
//!     velocity: Velocity,
//! }
//!
//! // A `Container` stores the objects of the object types it is built with.
//! let container = Container::builder().with::<Ball>().build();
//!
//! // Adding is queued; the index is known right away.
//! let ball = container
//!     .add_later(Ball { position: Position(0.0), velocity: Velocity(2.0) })
//!     .expect("the container stores balls");
//!
//! // A view locks components, in every object type that has all of them.
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<Position, Velocity>));
//! let mut view = container.lock_view(&movement);
//! for (_ball, position, velocity) in nalfecs::container_iter!(<Position, Velocity>, &mut view) {
//!     // Applied once the view is dropped.
//!     position.set_later(Position(position.0 + velocity.0));
//! }
//! drop(view);
//!
//! // One object, by its index.
//! let mut view = container.lock_view(&movement);
//! let (position, _velocity) =
//!     nalfecs::container_get!(<Position, Velocity>, &mut view, ball).unwrap();
//! assert_eq!(position.0, 2.0);
//! drop(view);
//!
//! container.remove_later(ball);
//! ```
//!
//! # Objects
//!
//! [`#[nalfecs::object]`](macro@object) is applied to a struct with named
//! fields; each field is a component. It generates an object container type
//! storing the objects (`BallContainer` for `Ball`, or the name given with
//! `container_name`), and implements [`Object`] for the struct. A
//! [`Container`] is built with the object types it stores
//! ([`Container::builder`]). The component types of an object must be different from each
//! other, `'static`, `Send` and `Sync`.
//!
//! An object's components are fixed by its type, on purpose: unlike in an
//! ECS, components are not added to or removed from a single object at
//! runtime. Knowing every object type's components up front is what keeps
//! each component in one dense array per object type, with no archetype
//! moves. An object that would gain or lose a component is a different
//! object type: remove it and add the other one, or model what varies as
//! an `Option` field, or as another object type that refers to it by its
//! [`ObjectIndex`].
//!
//! Generic objects are supported: every instantiation is its own object
//! type with its own container, so `LabelContainer<String>` and
//! `LabelContainer<u32>` can both be in a [`Container`]. Lifetime parameters
//! are not, because components must be `'static`.
//!
//! ```
//! use nalfecs::Container;
//!
//! pub struct Position(pub f32);
//!
//! // `Label<String>` and `Label<u32>` are two object types.
//! #[nalfecs::object]
//! pub struct Label<T> {
//!     position: Position,
//!     text: T,
//! }
//!
//! let container = Container::builder().with::<Label<String>>().with::<Label<u32>>().build();
//! container.add_later(Label { position: Position(0.0), text: "start".to_owned() }).unwrap();
//! container.add_later(Label { position: Position(1.0), text: 42u32 }).unwrap();
//!
//! // Both object types have a `Position`; only one has `u32` components.
//! assert_eq!(container.component_iter::<Position, _>(|positions| positions.count()), 2);
//! assert_eq!(container.component_iter::<u32, _>(|numbers| numbers.copied().sum::<u32>()), 42);
//! ```
//!
//! # Reading
//!
//! - [`Container::view_descriptor`] describes which components a view
//!   reads: a component list written with [`type_descriptors!`]. Make it
//!   once and reuse it.
//! - [`Container::lock_view`] locks them in every object type that has all
//!   of them, until the returned [`ComponentView`] is dropped.
//!   [`Container::lock_view_for_object`] only locks the object type of one
//!   object, and [`Container::try_lock_view`] fails instead of waiting.
//!   In async code, [`Container::lock_view_async`] waits without blocking
//!   the thread. Views only read, so they never conflict with each other:
//!   lock several together with a tuple, `container.lock_view((&a, &b))`.
//! - [`container_iter!`] iterates every object of a view; in hot loops,
//!   through `for_each` (see its Performance section). [`container_get!`]
//!   gets one object by its index. [`object_container_iter!`] iterates one
//!   object type's part of a view ([`ObjectContainerView`]).
//! - [`Container::component_iter`] and [`Container::component`] read a
//!   single component type, or one object's component, without a view
//!   descriptor.
//!
//! The macros hand out an [`ObjectRef`] for each object, and a
//! [`ComponentRef`] for each component, which reads like a reference. The
//! borrow checker ties them to their view, so they cannot outlive its locks.
//! The component list is part of the types of the view descriptor and its
//! views ([`ComponentList`]), so the macros' lists are checked against it
//! when they are compiled: a list that does not match the view's is a
//! compile error.
//!
//! ```
//! # use nalfecs::Container;
//! # pub struct Position(pub f32);
//! # pub struct Velocity(pub f32);
//! # #[nalfecs::object]
//! # pub struct Ball { position: Position, velocity: Velocity }
//! # let container = Container::builder().with::<Ball>().build();
//! let ball = container
//!     .add_later(Ball { position: Position(0.0), velocity: Velocity(1.0) })
//!     .unwrap();
//!
//! // One object: only its object type is locked.
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<Position, Velocity>));
//! let mut view = container.lock_view_for_object(&movement, ball);
//! if let Some((position, velocity)) =
//!     nalfecs::container_get!(<Position, Velocity>, &mut view, ball)
//! {
//!     assert_eq!(position.0 + velocity.0, 1.0);
//! }
//! drop(view);
//!
//! // Without waiting: fails if a lock the view needs is held for writing.
//! match container.try_lock_view(&movement) {
//!     Ok(mut view) => assert_eq!(nalfecs::container_iter!(<Position, Velocity>, &mut view).count(), 1),
//!     Err(nalfecs::WouldBlock) => { /* try again later */ }
//! }
//! ```
//!
//! # Writing
//!
//! Writes are made through the handles of a view, and applied once the view
//! is dropped (see [When operations are applied](#when-operations-are-applied)):
//!
//! - [`ComponentRef::set_later`] replaces a component's value.
//! - [`ComponentRef::update_later`] runs a closure on the component's value
//!   *as it is when the write is applied*. Use it whenever the new value
//!   depends on the old one: two `set_later`s computed from the same value
//!   lose one of the changes.
//! - [`ObjectRef::remove_later`] removes the object.
//!
//! None of them returns anything, and a write to an object that is removed
//! by the time it is applied is dropped. A view does not see its own writes.
//!
//! ```
//! # use nalfecs::Container;
//! pub struct Position(pub f32);
//! pub struct Health(pub i32);
//! pub struct Target(pub Option<nalfecs::ObjectIndex>);
//!
//! #[nalfecs::object]
//! pub struct Enemy { position: Position, health: Health }
//!
//! #[nalfecs::object]
//! pub struct Arrow { position: Position, target: Target }
//!
//! let container = Container::builder().with::<Enemy>().with::<Arrow>().build();
//! let enemy = container.add_later(Enemy { position: Position(5.0), health: Health(10) }).unwrap();
//! for _ in 0..2 {
//!     container.add_later(Arrow { position: Position(5.0), target: Target(Some(enemy)) }).unwrap();
//! }
//!
//! // Arrows hit their targets: two arrows, one enemy.
//! let arrows = container.view_descriptor(nalfecs::type_descriptors!(<Position, Target>));
//! let enemies = container.view_descriptor(nalfecs::type_descriptors!(<Position, Health>));
//! let (mut arrows, mut enemies) = container.lock_view((&arrows, &enemies));
//! for (arrow, position, target) in nalfecs::container_iter!(<Position, Target>, &mut arrows) {
//!     let Some((enemy_position, health)) =
//!         target.0.and_then(|t| nalfecs::container_get!(<Position, Health>, &mut enemies, t))
//!     else {
//!         arrow.remove_later();
//!         continue;
//!     };
//!     if enemy_position.0 == position.0 {
//!         // Each hit sees the health the previous one left.
//!         health.update_later(|health| health.0 -= 3);
//!         arrow.remove_later();
//!     }
//! }
//! drop((arrows, enemies));
//!
//! assert_eq!(container.component::<Health, _>(enemy, |health| health.0), Some(4));
//! assert_eq!(container.component_iter::<Target, _>(|targets| targets.count()), 0);
//! ```
//!
//! Writes that every object of a type gets by the same rule, like movement,
//! are one [bulk update](Container::update_all_later) instead: a closure,
//! queued once, and applied to every object of the object types a view
//! descriptor covers, as a loop over their components. It gets the
//! components it reads as `&A`, and those it writes (`mut A`) as
//! [`Mut<A>`](Mut), which records a change of a tracked component only if it
//! is written ([`Mut::set_if_changed`]: only if the value differs). It costs
//! one allocation, whatever the number of objects.
//!
//! ```
//! # use nalfecs::Container;
//! # pub struct Position(pub f32);
//! # pub struct Velocity(pub f32);
//! # #[nalfecs::object]
//! # pub struct Ball { position: Position, velocity: Velocity }
//! # let container = Container::builder().with::<Ball>().build();
//! # container.add_later(Ball { position: Position(0.0), velocity: Velocity(1.0) }).unwrap();
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
//! container.update_all_later(&movement, |(_ball, mut position, velocity)| {
//!     position.change().0 += velocity.0;
//! });
//! ```
//!
//! When the writes must be done right away, [`Container::write`] writes in
//! place: it locks the components a list marks `mut` for writing, waiting
//! for them like [`Container::lock_view`], and hands them out as `&mut`
//! until the closure it calls returns. [`Container::component_iter_mut`] and
//! [`Container::component_mut`] do the same for one component type.
//!
//! ```
//! # use nalfecs::Container;
//! # pub struct Position(pub f32);
//! # pub struct Velocity(pub f32);
//! # #[nalfecs::object]
//! # pub struct Ball { position: Position, velocity: Velocity }
//! # let container = Container::builder().with::<Ball>().build();
//! # container.add_later(Ball { position: Position(0.0), velocity: Velocity(1.0) }).unwrap();
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
//! container.write(&movement, |view| {
//!     nalfecs::container_iter!(<mut Position, Velocity>, view)
//!         .for_each(|(_ball, position, velocity)| position.0 += velocity.0);
//! });
//!
//! container.component_iter_mut::<Velocity, _>(|velocities| {
//!     velocities.for_each(|velocity| velocity.0 *= 2.0)
//! });
//! ```
//!
//! # Adding and removing objects
//!
//! [`Container::add_later`] queues an add, and returns the new object's
//! [`ObjectIndex`] right away. [`ObjectRef::remove_later`] (for an object of
//! a view) and [`Container::remove_later`] (for an index) queue a removal.
//! Queuing never waits for a lock, so it works while iterating a view:
//!
//! ```
//! # use nalfecs::Container;
//! # pub struct Health(pub i32);
//! # #[nalfecs::object]
//! # pub struct Enemy { health: Health }
//! # let container = Container::builder().with::<Enemy>().build();
//! # container.add_later(Enemy { health: Health(0) }).unwrap();
//! # container.add_later(Enemy { health: Health(5) }).unwrap();
//! let healths = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
//! for (enemy, health) in nalfecs::container_iter!(<Health>, healths, container) {
//!     if health.0 <= 0 {
//!         enemy.remove_later();
//!     }
//! }
//! assert_eq!(container.component_iter::<Health, _>(|healths| healths.count()), 1);
//! ```
//!
//! ## When operations are applied
//!
//! A view commits the writes and removals made through its handles when it
//! is dropped: its writes, then its removals, in the order they were made.
//! [`Container::add_later`], [`Container::remove_later`] and
//! [`Container::update_all_later`] commit right away. Committed operations
//! of an object type wait in one queue, in order, and are applied together.
//! If they add or remove objects, applying them holds every lock of the
//! object type; if they only write, it holds the object positions for
//! reading, and only the components they write (and those bulk updates
//! read), so views of the other components run meanwhile.
//!
//! Nobody waits to apply them: the next access does, a view about to be
//! locked before it takes any lock. A view does not start while operations
//! that change what it reads are queued: adds and removes of the object
//! types it covers, and writes of the components it reads. So whatever reads
//! a component sees every write of it queued before, and a view of other
//! components does not wait for them. Removals are also
//! tried right away, without waiting, if anyone subscribes to them (see
//! [Removed objects](#removed-objects)), so that they receive them as soon
//! as possible.
//!
//! - A thread ([`Container::lock_view`], [`Container::write`], ...) applies
//!   them, waiting for the locks. A waiting writer goes first, so this always
//!   gets through, however much views overlap.
//! - A task ([`Container::lock_view_async`]) tries to, and if it cannot, it
//!   waits until they are applied, its read locks untaken. The views in the
//!   way wake it once they are dropped.
//! - [`Container::try_lock_view`] fails with [`WouldBlock`] if it cannot
//!   apply them.
//!
//! So queued writes cannot starve, and neither can readers: a reader waits
//! for the operations queued when it arrived, not for those queued after.
//! [`Container::apply_pending`] applies everything, waiting; and
//! [`Container::pending_operations`] counts what waits.
//!
//! Applying runs under the object type's locks; destructors do not. Removed
//! components, and the values `set_later` replaced, are dropped once the
//! locks are released. A panicking destructor or closure panics in the
//! access applying it. The buffers of the queued writes are reused, so
//! writing later every frame allocates nothing once they have grown to fit.
//!
//! ## Optional components
//!
//! A view covers the object types that have all its components. Mark a
//! component optional with `?` (see [`OptionalRead`]) and the view also
//! covers object types without it; the macros yield an `Option`
//! for it, `None` for those objects:
//!
//! ```
//! # use nalfecs::Container;
//! pub struct Position(pub f32);
//! pub struct Velocity(pub f32);
//!
//! #[nalfecs::object]
//! pub struct Ball { position: Position, velocity: Velocity }
//!
//! // Walls do not move.
//! #[nalfecs::object]
//! pub struct Wall { position: Position }
//!
//! # let container = Container::builder().with::<Ball>().with::<Wall>().build();
//! # container.add_later(Ball { position: Position(0.0), velocity: Velocity(1.0) }).unwrap();
//! # container.add_later(Wall { position: Position(5.0) }).unwrap();
//! let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position, ?Velocity>));
//! let mut view = container.lock_view(&positions);
//! for (_object, position, velocity) in nalfecs::container_iter!(<Position, ?Velocity>, &mut view) {
//!     let moving = velocity.is_some();
//!     println!("an object at {}, moving: {moving}", position.0);
//! }
//! ```
//!
//! An optional component is only locked in the object types that have it.
//! But the view covers the other object types too, and holds their object
//! positions to list their objects, so the operations queued on those
//! object types are applied after the view is dropped, like for any view
//! covering them. A view with only optional components covers every object
//! type.
//!
//! ## Change detection
//!
//! Mark a component `#[track_changes]` and every object records when its
//! component last changed. Then `changed A` in [`container_iter!`] and
//! [`object_container_iter!`] yields only the objects whose `A` changed after
//! the view's [`ComponentView::with_since`] tick. Keep the
//! [`ComponentView::change_tick`] of each view and pass it next time:
//!
//! ```
//! # use nalfecs::{ChangeTick, Container};
//! pub struct Position(pub f32);
//! pub struct Sprite(pub u32);
//!
//! #[nalfecs::object]
//! pub struct Ball {
//!     #[track_changes]
//!     position: Position,
//!     sprite: Sprite,
//! }
//! # let container = Container::builder().with::<Ball>().build();
//! # container.add_later(Ball { position: Position(0.0), sprite: Sprite(0) }).unwrap();
//!
//! // Moves the balls: a queued write is a change once it is applied.
//! let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
//! let mut view = container.lock_view(&positions);
//! for (_ball, position) in nalfecs::container_iter!(<Position>, &mut view) {
//!     if position.0 < 10.0 {
//!         position.update_later(|position| position.0 += 1.0);
//!     }
//! }
//! drop(view);
//!
//! // Redraws only the balls that moved since the last redraw.
//! let mut last_redraw = ChangeTick::START;
//! let redraw = container.view_descriptor(nalfecs::type_descriptors!(<changed Position, Sprite>));
//! let mut view = container.lock_view(&redraw).with_since(last_redraw);
//! for (_ball, position, sprite) in nalfecs::container_iter!(<changed Position, Sprite>, &mut view) {
//!     println!("draw sprite {} at {}", sprite.0, position.0);
//! }
//! last_redraw = view.change_tick();
//! ```
//!
//! - Adding an object counts as changing its tracked components.
//! - `added` (an entry without a type, like `<added, Position>`) yields
//!   only the objects added after the same tick. It works for every object
//!   type, tracked components or not: each object records when it was
//!   added. `added` and `changed` entries must all hold for an object to be
//!   yielded.
//!
//!   ```
//!   # use nalfecs::{ChangeTick, Container};
//!   # pub struct Position(pub f32);
//!   # #[nalfecs::object]
//!   # pub struct Ball { position: Position }
//!   # let container = Container::builder().with::<Ball>().build();
//!   // Sets up each new ball once: `added` selects the balls added since the
//!   // last look.
//!   let new_balls = container.view_descriptor(nalfecs::type_descriptors!(<added, Position>));
//!   let mut last_look = ChangeTick::START;
//!
//!   container.add_later(Ball { position: Position(0.0) }).unwrap();
//!   let mut view = container.lock_view(&new_balls).with_since(last_look);
//!   assert_eq!(nalfecs::container_iter!(<added, Position>, &mut view).count(), 1);
//!   last_look = view.change_tick();
//!   drop(view);
//!
//!   // Nothing was added since.
//!   let mut view = container.lock_view(&new_balls).with_since(last_look);
//!   assert_eq!(nalfecs::container_iter!(<added, Position>, &mut view).count(), 0);
//!   ```
//! - `set_later` and `update_later` always count as a change, with the tick
//!   of the batch that applies them.
//! - Writing in place ([`Container::write`]), a tracked component is
//!   written only through the [`Mut`] that `track mut A` yields:
//!   [`Mut::change`] gives a mutable reference and [`Mut::set`] replaces the
//!   value, both recording the change. Reading through it does not. Plain
//!   `mut A` on a tracked component panics, since its writes would go
//!   unrecorded. [`Container::component_iter_mut`] cannot tell which
//!   components it writes, so it records every tracked component it hands
//!   out as changed.
//! - Components that are not tracked cost nothing extra. `changed A` on one
//!   panics, saying to mark it `#[track_changes]`.
//! - The ticks follow the order in which the locks were held, so a reader
//!   that keeps its last tick never misses a change, even from other
//!   threads.
//! - `changed` and `added` cannot report removed objects; subscribe to
//!   removals for those (see [Removed objects](#removed-objects)).
//!
//! ## Removed objects
//!
//! [`Container::subscribe_to_removals`] takes a view descriptor and
//! returns a [`RemovalReceiver`], which receives every object removed from
//! the object types the descriptor covers, as a [`RemovedObject`]: its
//! former index, and read-only access to its components
//! ([`RemovedObject::component`]). Every subscriber receives every such
//! object, shared; it is dropped once the last of them drops it. Without
//! subscribers, nothing changes: it is dropped when its removal is applied.
//!
//! Read with [`RemovalReceiver::drain`], without waiting, or
//! [`RemovalReceiver::recv`] in async code. [`removed_iter!`] reads the
//! drained objects like a view. The queue is unbounded, so reading it
//! regularly is the subscriber's responsibility; dropping the receiver ends
//! the subscription.
//!
//! ```
//! # use nalfecs::Container;
//! # pub struct Position(pub f32);
//! # #[nalfecs::object]
//! # pub struct Ball { position: Position }
//! # let container = Container::builder().with::<Ball>().build();
//! let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
//! let mut removals = container.subscribe_to_removals(&positions);
//!
//! let remove_a_ball = |at: f32| {
//!     let ball = container.add_later(Ball { position: Position(at) }).unwrap();
//!     container.remove_later(ball);
//! };
//!
//! // Every frame, without waiting, like a view.
//! remove_a_ball(1.0);
//! let removed = removals.drain();
//! for (index, position) in nalfecs::removed_iter!(<Position>, &removed) {
//!     println!("{index:?} was removed at {}", position.0);
//! }
//!
//! // In async code, waiting for the next one.
//! # tokio::runtime::Runtime::new().unwrap().block_on(async {
//! remove_a_ball(2.0);
//! let removed = removals.recv().await.unwrap();
//! assert_eq!(removed.component::<Position>().unwrap().0, 2.0);
//! # });
//! ```
//!
//! # Indices
//!
//! An [`ObjectIndex`] stays valid while its object exists, even though
//! removing other objects moves its components. Once the object is
//! removed, its index finds nothing, even if a new object reuses the slot.
//! Indices only work with the [`Container`] (and its clones) that made
//! them.
//!
//! ```
//! # use nalfecs::Container;
//! # pub struct Position(pub f32);
//! # #[nalfecs::object]
//! # pub struct Ball { position: Position }
//! let new_container = || Container::builder().with::<Ball>().build();
//! let container = new_container();
//! let add = |at: f32| container.add_later(Ball { position: Position(at) }).unwrap();
//!
//! let first = add(1.0);
//! let second = add(2.0);
//! container.remove_later(first);
//! // May reuse the slot of `first`.
//! let _third = add(3.0);
//!
//! let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
//! let mut view = container.lock_view(&positions);
//! // The removed object is gone for good.
//! assert!(nalfecs::container_get!(<Position>, &mut view, first).is_none());
//! // `second` was moved when `first` was removed, and is still found.
//! let (position,) = nalfecs::container_get!(<Position>, &mut view, second).unwrap();
//! assert_eq!(position.0, 2.0);
//! drop(view);
//!
//! // Another `Container` finds nothing with it.
//! let other = new_container();
//! assert_eq!(other.component::<Position, _>(second, |position| position.0), None);
//! ```
//!
//! # Concurrency
//!
//! [`Container`] is cheap to clone and can be shared between threads. Views
//! only read, so they share their locks; writing in place
//! ([`Container::write`]) and applying queued operations take them for
//! writing. Keep views short-lived: while a view holds an object type, the
//! operations queued on it wait, and so do new views of it.
//!
//! All locks are taken in one fixed order, so threads cannot deadlock each
//! other. A thread can still deadlock itself: by locking a view, writing in
//! place, or calling [`Container::apply_pending`], while it holds a view.
//! These panic instead (in every build). To hold several views at once, lock
//! them together: `container.lock_view((&arrows, &enemies))`; or use
//! [`Container::try_lock_view`], which never waits.
//!
//! In async code, lock views with [`Container::lock_view_async`]: it waits
//! for the locks by yielding to the executor, never by blocking the thread,
//! so it works while other tasks hold views, even tasks on the same thread
//! (on a single-threaded executor, and on the web), where
//! [`Container::lock_view`] panics.
//!
//! A task can hold views across `.await`s, and lock more later, so tasks can
//! wait for each other in a cycle: for operations queued on an object type
//! another task's view holds, or for a thread writing in place that holds
//! part of what they need. None of them would ever get its locks. Whoever
//! would close such a cycle panics instead, a task in
//! [`Container::lock_view_async`] or a thread in [`Container::lock_view`] or
//! [`Container::write`]. To avoid it, lock the views a task needs together,
//! or drop the views it holds before it awaits another.
//!
//! ```
//! # use nalfecs::Container;
//! # pub struct Position(pub f32);
//! # pub struct Velocity(pub f32);
//! # #[nalfecs::object]
//! # pub struct Ball { position: Position, velocity: Velocity }
//! # let container = Container::builder().with::<Ball>().build();
//! let ball = || Ball { position: Position(0.0), velocity: Velocity(1.0) };
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<Position, Velocity>));
//!
//! // Threads share the container: one moves the balls while another adds
//! // some.
//! std::thread::scope(|scope| {
//!     scope.spawn(|| {
//!         for (_ball, position, velocity) in
//!             nalfecs::container_iter!(<Position, Velocity>, movement, container)
//!         {
//!             let velocity = velocity.0;
//!             position.update_later(move |position| position.0 += velocity);
//!         }
//!     });
//!     scope.spawn(|| {
//!         container.add_later(ball()).unwrap();
//!     });
//! });
//!
//! // Async tasks too; a clone shares the same objects.
//! # tokio::runtime::Runtime::new().unwrap().block_on(async {
//! let task = tokio::spawn({
//!     let container = container.clone();
//!     async move {
//!         container.add_later(ball()).unwrap();
//!         tokio::task::yield_now().await;
//!     }
//! });
//! task.await.unwrap();
//! # });
//!
//! assert_eq!(container.component_iter::<Position, _>(|positions| positions.count()), 2);
//! ```

// `unsafe` only in the small buffer of `inline_vec`, which allows it.
#![deny(unsafe_code)]
#![warn(missing_docs)]

// Lets code generated by the macros name this crate `::nalfecs` from inside it.
extern crate self as nalfecs;

mod bulk;
mod change_tick;
mod component_access;
mod component_access_type;
mod component_container;
mod component_iter;
mod component_list;
mod component_view;
mod component_view_descriptor;
mod component_view_descriptor_for_object_container;
mod container;
mod deadlock;
mod inline_vec;
mod lock_async;
mod lock_tracking;
#[cfg(all(test, nalfecs_loom))]
mod loom_tests;
mod missing_container_for_object_type;
mod object;
mod object_container;
mod object_container_index;
mod object_container_view;
mod object_index;
mod object_index_in_object_container;
mod object_positions;
mod removal;
mod sync;
mod view_descriptors;
mod would_block;
mod writes;

pub use bulk::{BulkAccess, BulkList, BulkUpdate};
pub use change_tick::{ChangeTick, Mut, TrackedComponents, TrackedIterMut};
pub use component_container::*;
pub use component_iter::*;
pub use component_list::{
    Access, AccessList, AccessListTail, ComponentList, OptionalRead, OptionalWrite, Read,
    ReadAccess, ReadOnlyAccessList, ReadOnlyAccessListTail, Write,
};
pub use component_view::*;
pub use component_view_descriptor::*;
pub use container::*;
pub use lock_async::LockView;
pub use missing_container_for_object_type::{MissingContainerForObjectType, ObjectNotAdded};
/// Makes a struct an object: each of its named fields is a component.
///
/// Generates, next to the struct:
/// - the object container type (`BallContainer` for `Ball`), with the
///   struct's visibility and generic parameters, and a `new()` function.
///   [`Container::builder`] makes it from the object type
///   (`.with::<Ball>()`), or hand it to [`Container::new`].
/// - an [`Object`] implementation for the struct.
///
/// # Arguments
///
/// - `container_name = "Balls"`, or `container_name = Balls` (optional):
///   another name for the generated container type. Without it, the
///   struct's name followed by `Container`, like `BallContainer` for
///   `Ball`.
/// - `debug`: prints the generated code while compiling.
///
/// Mark a field `#[track_changes]` to record when each object's component
/// changes (see [change detection](crate#change-detection)).
///
/// # Example
///
/// ```
/// pub struct Position(pub f32);
/// pub struct Velocity(pub f32);
///
/// #[nalfecs::object]
/// pub struct Ball {
///     position: Position,
///     velocity: Velocity,
/// }
///
/// // Generic objects: each instantiation is its own object type. Its
/// // container is `MarkerContainer<T>`.
/// #[nalfecs::object]
/// pub struct Marker<T> {
///     position: Position,
///     label: T,
/// }
///
/// let container = nalfecs::Container::builder()
///     .with::<Ball>()
///     .with::<Marker<&'static str>>()
///     .with::<Marker<u32>>()
///     .build();
/// ```
///
/// # Compile errors
///
/// - A struct without named fields, or without fields.
/// - Lifetime parameters: components must be `'static`.
/// - Components that are not `Send` and `Sync`.
/// - Two components of the same type. For generic objects, where it depends
///   on the parameters (`a: A, b: B`), [`Container::new`] panics instead.
/// - `#[track_changes]` with arguments: it takes none.
pub use nalfecs_macros::object;
pub use removal::{RemovalReceiver, RemovalRecv, RemovedObject, RemovedObjects};
pub use view_descriptors::{ReadOnlyViewDescriptors, ViewDescriptors};

/// The components a view needs, and how, for
/// [`Container::view_descriptor`]: its component list.
///
/// `type_descriptors!(<A, ?B>)` reads `A`, and optionally reads `B` (see
/// [`OptionalRead`]): what views locked with [`Container::lock_view`] take.
/// For [`Container::write`], `mut C` writes `C` in place (and `?mut D`
/// optionally). It is a [`ComponentList`] of
/// [`component_list!`]`(<A, ?B>)`, the type the view descriptor and its
/// views carry. It accepts the same lists as the other macros: `changed A`
/// reads `A`, `track mut A` writes it, and `added` is not part of it. Lists
/// can be of any length.
///
/// # Compile errors
///
/// - An empty list.
/// - A component type listed twice under the same name (twice under
///   different names, like a type alias, makes
///   [`Container::view_descriptor`] panic).
/// - `mut` in a descriptor for [`Container::lock_view`] (and the other
///   view locks): views only read.
///
/// ```
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = nalfecs::Container::builder().with::<Ball>().build();
/// let movement = container.view_descriptor(nalfecs::type_descriptors!(<
///     Position,
///     Velocity,
/// >));
///
/// let mut view = container.lock_view(&movement);
/// for (_ball, position, velocity) in nalfecs::container_iter!(<Position, Velocity>, &mut view) {
///     position.set_later(Position(position.0 + velocity.0));
/// }
/// ```
pub use nalfecs_macros::type_descriptors;

/// The type of a view's component list, to name the types that carry it:
/// [`ComponentView`], [`ObjectContainerView`], [`ComponentViewDescriptor`]
/// and [`ComponentList`].
///
/// `component_list!(<A, mut B, ?C>)` is `(Read<A>, (Write<B>,
/// (OptionalRead<C>, ())))`: nested, so that a list can be of any length. It
/// accepts the same lists as [`type_descriptors!`].
///
/// Name it with a `type` alias: written out in a signature, the nested type
/// is complex enough for clippy's `type_complexity` lint, which does not
/// check aliases.
///
/// ```
/// # use nalfecs::Container;
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::builder().with::<Ball>().build();
/// type Movement = nalfecs::component_list!(<Position, Velocity>);
///
/// fn movement(view: &mut nalfecs::ComponentView<'_, Movement>) {
///     for (_ball, position, velocity) in nalfecs::container_iter!(<Position, Velocity>, view) {
///         let velocity = velocity.0;
///         position.update_later(move |position| position.0 += velocity);
///     }
/// }
///
/// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Position, Velocity>));
/// movement(&mut container.lock_view(&view_desc));
/// ```
pub use nalfecs_macros::component_list;

/// Iterates every object of a [`ComponentView`].
///
/// `container_iter!(<A, ?B>, &mut view)` yields `(ObjectRef, ComponentRef<A>,
/// Option<ComponentRef<B>>)`: a handle for the object, which knows its
/// [`ObjectIndex`] and can [remove it](ObjectRef::remove_later), and one for
/// each component, which reads like `&A` and
/// [writes later](ComponentRef::set_later). List the components like the
/// view descriptor's [`type_descriptors!`], in the same order, with `?`
/// where it asked for an optional one. Another list is a compile error (a
/// mismatched [`ComponentView`] type).
///
/// In a view of [`Container::write`], `mut C` yields `&mut C`, written in
/// place, and `?mut D` yields `Option<&mut D>`.
///
/// For [change detection](crate#change-detection): `changed A` yields the
/// `A` only of the objects whose `A` changed after the view's
/// [`ComponentView::with_since`] tick; `added` (without a type, and
/// without a place in the tuple) keeps only the objects added after it;
/// `track mut A` (or `?track mut A`), in a view of [`Container::write`],
/// yields a [`Mut<A>`](Mut), which reads like `&A` and writes through
/// [`Mut::change`] and [`Mut::set`], recording the change.
///
/// ```
/// # use nalfecs::Container;
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::builder().with::<Ball>().build();
/// # container.add_later(Ball { position: Position(0.0), velocity: Velocity(1.0) }).unwrap();
/// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Position, Velocity>));
/// let mut view = container.lock_view(&view_desc);
/// for (ball, position, velocity) in nalfecs::container_iter!(<Position, Velocity>, &mut view) {
///     if velocity.0 == 0.0 {
///         ball.remove_later();
///     } else {
///         position.set_later(Position(position.0 + velocity.0));
///     }
/// }
/// ```
///
/// # Locking the view in the macro
///
/// `container_iter!(<A, B>, view_desc, container)` locks the view itself,
/// with [`Container::lock_view`], and unlocks it at the end of the
/// statement: use the iterator in that statement, in a `for` loop or a chain
/// that consumes it. Both `view_desc` and `&view_desc` are accepted, and so
/// are `container` and `&container`. Like [`Container::lock_view`], it
/// panics if the thread already holds a view, so it cannot be nested in
/// another view's loop: lock the views together with
/// [`Container::lock_view`] there, and pass them.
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
/// for (_ball, position, velocity) in nalfecs::container_iter!(<Position, Velocity>, movement, container) {
///     position.set_later(Position(position.0 + velocity.0));
/// }
/// ```
///
/// # Performance
///
/// In a hot loop, prefer [`Iterator::for_each`] (or another method that
/// consumes the iterator: `fold`, `sum`, `count`, `collect`) to a `for`
/// loop. Those run each object type's objects as one tight loop, which the
/// compiler can vectorise. A `for` loop asks for one object at a time,
/// checking each time whether the object type's objects are used up, which
/// it cannot vectorise: on 100,000 objects, about 3.5 times slower. Looping
/// over [`ComponentView::object_container_views_mut`] with
/// [`object_container_iter!`] is as fast as `for_each`.
///
/// A loop that writes every object is faster in place, with
/// [`Container::write`], than queuing each write:
///
/// ```
/// # use nalfecs::Container;
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::builder().with::<Ball>().build();
/// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
/// container.write(&view_desc, |view| {
///     nalfecs::container_iter!(<mut Position, Velocity>, view)
///         .for_each(|(_ball, position, velocity)| position.0 += velocity.0);
/// });
/// ```
///
/// # Panics
///
/// - If `mut A` (or `?mut A`) names a component marked `#[track_changes]`:
///   use `track mut A`.
/// - If `changed A` names a component that is not marked
///   `#[track_changes]`.
pub use nalfecs_macros::container_iter;

/// Gets the components of one object from a [`ComponentView`].
///
/// `container_get!(<A, ?B>, &mut view, object_index)` returns
/// `Option<(ComponentRef<A>, Option<ComponentRef<B>>)>`: `None` if the
/// object does not exist (anymore), or is not in the view. List the
/// components like for [`container_iter!`] (`mut` and `track mut` in a view
/// of [`Container::write`]). `changed` and `added` are not allowed: they
/// select objects to iterate.
///
/// ```
/// # use nalfecs::Container;
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::builder().with::<Ball>().build();
/// let ball = container
///     .add_later(Ball { position: Position(1.0), velocity: Velocity(0.0) })
///     .unwrap();
///
/// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
/// // Only locks the object type of `ball`.
/// let mut view = container.lock_view_for_object(&view_desc, ball);
/// let (position,) = nalfecs::container_get!(<Position>, &mut view, ball).unwrap();
/// assert_eq!(position.0, 1.0);
/// ```
///
/// # Panics
///
/// - If `mut A` (or `?mut A`) names a component marked `#[track_changes]`:
///   use `track mut A`.
pub use nalfecs_macros::container_get;

/// Iterates the objects of one object type in a view: an
/// [`ObjectContainerView`], as yielded by
/// [`ComponentView::object_container_views_mut`].
///
/// `object_container_iter!(<A, ?B>, object_container_view)` yields
/// `(ComponentRef<A>, Option<ComponentRef<B>>)`, without the objects. List
/// the components like for [`container_iter!`]: the same entries are
/// accepted, `changed` and `added` included, and in a view of
/// [`Container::write`] `mut` and `track mut`. `changed` and `added`
/// compare with the view's [`ObjectContainerView::since`] tick.
///
/// ```
/// # use nalfecs::Container;
/// # pub struct Position(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position }
/// # let container = Container::builder().with::<Ball>().build();
/// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
/// let mut view = container.lock_view(&view_desc);
/// for object_container_view in view.object_container_views_mut() {
///     for (position,) in nalfecs::object_container_iter!(<Position>, object_container_view) {
///         position.set_later(Position(0.0));
///     }
/// }
/// ```
///
/// # Panics
///
/// - If `mut A` (or `?mut A`) names a component marked `#[track_changes]`:
///   use `track mut A`.
/// - If `changed A` names a component that is not marked
///   `#[track_changes]`.
pub use nalfecs_macros::object_container_iter;

/// Iterates removed objects like a view: the ones taken by
/// [`RemovalReceiver::drain`], or any references to [`RemovedObject`]s.
///
/// `removed_iter!(<A, ?B>, &removed)` yields `(ObjectIndex, &A,
/// Option<&B>)`: the object's former index and its components, read-only. Like a view,
/// it covers the objects that have every non-optional component, and yields
/// `None` for an optional one they do not have. The components need not be
/// the ones of the subscription's view descriptor, which only selects the
/// object types.
///
/// Removed objects can only be read: `mut`, `track mut`, `changed` and
/// `added` are compile errors.
///
/// ```
/// # use nalfecs::Container;
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # #[nalfecs::object]
/// # pub struct Wall { position: Position }
/// # let container = Container::builder().with::<Ball>().with::<Wall>().build();
/// let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
/// let mut removals = container.subscribe_to_removals(&positions);
/// let ball = container.add_later(Ball { position: Position(1.0), velocity: Velocity(2.0) });
/// let wall = container.add_later(Wall { position: Position(3.0) });
/// container.remove_later(ball.unwrap());
/// container.remove_later(wall.unwrap());
///
/// let removed = removals.drain();
/// // Both have a position; only the ball has a velocity.
/// let positions: Vec<_> = nalfecs::removed_iter!(<Position, ?Velocity>, &removed)
///     .map(|(_index, position, velocity)| (position.0, velocity.map(|velocity| velocity.0)))
///     .collect();
/// assert_eq!(positions, [(1.0, Some(2.0)), (3.0, None)]);
/// // Only the ball has both.
/// assert_eq!(nalfecs::removed_iter!(<Position, Velocity>, &removed).count(), 1);
///
/// // One object, as received by `recv`.
/// # let other = container.add_later(Wall { position: Position(4.0) }).unwrap();
/// # container.remove_later(other);
/// # tokio::runtime::Runtime::new().unwrap().block_on(async {
/// let one = removals.recv().await.unwrap();
/// for (_index, position) in nalfecs::removed_iter!(<Position>, [&one]) {
///     assert_eq!(position.0, 4.0);
/// }
/// # });
/// ```
pub use nalfecs_macros::removed_iter;

/// Like [`container_iter!`], and prints the generated code while compiling.
pub use nalfecs_macros::container_iter_debug;

/// Like [`container_get!`], and prints the generated code while compiling.
pub use nalfecs_macros::container_get_debug;
pub use object::*;
pub use object_container::{ObjectContainer, ObjectContainerFor};
pub use object_container_index::*;
pub use object_container_view::{ComponentContainerSplitter, ObjectContainerView};
pub use object_index::*;
pub use object_index_in_object_container::*;
pub use would_block::*;
pub use writes::{ComponentRef, ObjectRef};

#[doc(hidden)]
#[path = "private.rs"]
pub mod __private;

/// Compiles and runs the README's examples as doc tests, so they cannot go
/// out of date. Only in this workspace: a packaged crate has its README
/// elsewhere, but its doc tests are not run.
#[cfg(doctest)]
#[doc = include_str!("../../README.md")]
struct ReadmeDoctests;
