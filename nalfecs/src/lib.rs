//! Structure-of-arrays storage for game objects, built for concurrent
//! access.
//!
//! Mark a struct with [`#[nalfecs::object]`](object) and each of its fields
//! becomes a *component*: instead of storing whole objects, nalfecs stores
//! every component type in its own dense array. Systems then lock just the
//! components they need, for reading or for writing, and many threads can
//! work on different components (or read the same ones) at the same time.
//!
//! # Example
//!
//! ```
//! use nalfecs::{Container, ObjectContainer};
//!
//! pub struct Position(pub f32);
//! pub struct Velocity(pub f32);
//!
//! // Generates `BallContainer`, which stores the components of `Ball`s.
//! #[nalfecs::object(container_name = "BallContainer")]
//! pub struct Ball {
//!     position: Position,
//!     velocity: Velocity,
//! }
//!
//! // A `Container` holds one object container for each object type.
//! let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
//!
//! // Objects are added (and removed) in a deferred scope, and appear when
//! // it ends.
//! let ball = container.deferred(|deferred| {
//!     deferred
//!         .add(Ball { position: Position(0.0), velocity: Velocity(2.0) })
//!         .expect("the container stores balls")
//! });
//!
//! // A view locks components: here positions for writing and velocities
//! // for reading, in every object type that has both.
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
//! let mut view = container.lock_view(&movement);
//! for (_index, position, velocity) in nalfecs::container_iter!(<mut Position, Velocity>, &mut view) {
//!     position.0 += velocity.0;
//! }
//!
//! // One object, by its index.
//! let (position, _velocity) =
//!     nalfecs::container_get!(<mut Position, Velocity>, &mut view, ball).unwrap();
//! assert_eq!(position.0, 2.0);
//! drop(view);
//!
//! container.deferred(|deferred| {
//!     assert!(deferred.remove::<Ball>(ball));
//! });
//! ```
//!
//! # Objects
//!
//! [`#[nalfecs::object]`](object) is applied to a struct with named fields;
//! each field is a component. It generates an object container type (named
//! by `container_name`) storing the objects, and implements [`Object`] for
//! the struct. The component types of an object must be different from each
//! other, `'static`, `Send` and `Sync`.
//!
//! Generic objects are supported: every instantiation is its own object
//! type with its own container, so `BoxContainer<u32>` and
//! `BoxContainer<f32>` can both be in a [`Container`]. Lifetime parameters
//! are not, because components must be `'static`.
//!
//! ```
//! use nalfecs::{Container, ObjectContainer};
//!
//! pub struct Position(pub f32);
//!
//! // `Label<String>` and `Label<u32>` are two object types.
//! #[nalfecs::object(container_name = "LabelContainer")]
//! pub struct Label<T> {
//!     position: Position,
//!     text: T,
//! }
//!
//! let container = Container::new([
//!     Box::new(LabelContainer::<String>::new()) as Box<dyn ObjectContainer>,
//!     Box::new(LabelContainer::<u32>::new()) as Box<dyn ObjectContainer>,
//! ]);
//! container.deferred(|deferred| {
//!     let _ = deferred.add(Label { position: Position(0.0), text: "start".to_owned() });
//!     let _ = deferred.add(Label { position: Position(1.0), text: 42u32 });
//! });
//!
//! // Both object types have a `Position`; only one has `u32` components.
//! assert_eq!(container.component_iter::<Position, _>(|positions| positions.count()), 2);
//! assert_eq!(container.component_iter::<u32, _>(|numbers| numbers.copied().sum::<u32>()), 42);
//! ```
//!
//! # Adding and removing objects
//!
//! Objects are added and removed only through the [`Deferred`] handle of a
//! [`Container::deferred`] or [`Container::deferred_async`] scope. Adds and
//! removes are queued, and committed when the scope ends, so they cannot be
//! forgotten. An added object's [`ObjectIndex`] is returned right away.
//!
//! Committed operations are applied in order, as soon as their object type
//! is free: by the end of the scope, or, if a view holds the object type
//! then, by the next access that finds it free (locking a view of it,
//! ending another scope that changes it, [`Container::try_apply_pending`]).
//! Applying never waits, except in [`Container::apply_pending`], so ending a
//! scope never blocks, in async code and on the web too.
//!
//! Queuing never waits for a lock either, so it can be done while iterating
//! a view:
//!
//! ```
//! # use nalfecs::{Container, ObjectContainer};
//! # pub struct Health(pub i32);
//! # #[nalfecs::object(container_name = "EnemyContainer")]
//! # pub struct Enemy { health: Health }
//! # let container = Container::new([Box::new(EnemyContainer::new()) as Box<dyn ObjectContainer>]);
//! # container.deferred(|deferred| {
//! #     let _ = deferred.add(Enemy { health: Health(0) });
//! #     let _ = deferred.add(Enemy { health: Health(5) });
//! # });
//! let health = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
//! container.deferred(|deferred| {
//!     let mut view = container.lock_view(&health);
//!     for (index, health) in nalfecs::container_iter!(<Health>, &mut view) {
//!         if health.0 <= 0 {
//!             deferred.remove::<Enemy>(index);
//!         }
//!     }
//!     // Dropped before the scope ends, so the removal is applied right away.
//! });
//! assert_eq!(container.component_iter::<Health, _>(|healths| healths.count()), 1);
//! ```
//!
//! # Reading and writing components
//!
//! - [`Container::view_descriptor`] describes which components a view
//!   needs, and how: a component list written with [`type_descriptors!`].
//!   Make it once and reuse it.
//! - [`Container::lock_view`] locks them in every object type that has all
//!   of them, until the returned [`ComponentView`] is dropped.
//!   [`Container::lock_view_for_object`] only locks the object type of one
//!   object, and [`Container::try_lock_view`] fails instead of waiting.
//! - [`container_iter!`] iterates every object of a view, with its index;
//!   in hot loops, through `for_each` (see its Performance section).
//!   [`container_get!`] gets one object by its index.
//!   [`object_container_iter!`] iterates one object type's part of a view
//!   ([`ObjectContainerView`]).
//! - [`Container::component_iter`] and [`Container::component_iter_mut`]
//!   iterate a single component type.
//!
//! The borrow checker ties every component reference to its view, so
//! references cannot outlive the locks. The component list is part of the
//! types of the view descriptor and its views ([`ComponentList`]), so the
//! macros' lists are checked against it when they are compiled: a list that
//! does not match the view's is a compile error.
//!
//! ```
//! # use nalfecs::{Container, ObjectContainer};
//! # pub struct Position(pub f32);
//! # pub struct Velocity(pub f32);
//! # #[nalfecs::object(container_name = "BallContainer")]
//! # pub struct Ball { position: Position, velocity: Velocity }
//! # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
//! let ball = container.deferred(|deferred| {
//!     deferred.add(Ball { position: Position(0.0), velocity: Velocity(1.0) }).unwrap()
//! });
//!
//! // One component type, without a view descriptor.
//! container.component_iter_mut::<Velocity, _>(|velocities| {
//!     velocities.for_each(|velocity| velocity.0 *= 2.0)
//! });
//!
//! // One object: only its object type is locked.
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
//! let mut view = container.lock_view_for_object(&movement, ball);
//! if let Some((position, velocity)) =
//!     nalfecs::container_get!(<mut Position, Velocity>, &mut view, ball)
//! {
//!     position.0 += velocity.0;
//! }
//! drop(view);
//!
//! // Without waiting: fails if a lock the view needs is held by another view.
//! match container.try_lock_view(&movement) {
//!     Ok(mut view) => {
//!         for (_index, position, _velocity) in
//!             nalfecs::container_iter!(<mut Position, Velocity>, &mut view)
//!         {
//!             assert_eq!(position.0, 2.0);
//!         }
//!     }
//!     Err(nalfecs::WouldBlock) => { /* try again later */ }
//! }
//! ```
//!
//! ## Optional components
//!
//! A view covers the object types that have all its components. Mark a
//! component optional with `?` (see [`OptionalRead`]) and the view also
//! covers object types without it; the macros yield an `Option`
//! for it, `None` for those objects:
//!
//! ```
//! # use nalfecs::{Container, ObjectContainer};
//! pub struct Position(pub f32);
//! pub struct Velocity(pub f32);
//!
//! #[nalfecs::object(container_name = "BallContainer")]
//! pub struct Ball { position: Position, velocity: Velocity }
//!
//! // Walls do not move.
//! #[nalfecs::object(container_name = "WallContainer")]
//! pub struct Wall { position: Position }
//!
//! # let container = Container::new([
//! #     Box::new(BallContainer::new()) as Box<dyn ObjectContainer>,
//! #     Box::new(WallContainer::new()) as Box<dyn ObjectContainer>,
//! # ]);
//! # container.deferred(|deferred| {
//! #     let _ = deferred.add(Ball { position: Position(0.0), velocity: Velocity(1.0) });
//! #     let _ = deferred.add(Wall { position: Position(5.0) });
//! # });
//! let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position, ?Velocity>));
//! let mut view = container.lock_view(&positions);
//! for (_index, position, velocity) in nalfecs::container_iter!(<Position, ?Velocity>, &mut view) {
//!     let moving = velocity.is_some();
//!     println!("an object at {}, moving: {moving}", position.0);
//! }
//! ```
//!
//! An optional component is only locked in the object types that have it.
//! But the view covers the other object types too, and holds their object
//! positions to list their objects, so the changes to those object types
//! are applied after the view is dropped, like for any view covering them.
//! A view with only optional components covers every object type.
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
//! # use nalfecs::{ChangeTick, Container, ObjectContainer};
//! pub struct Position(pub f32);
//! pub struct Sprite(pub u32);
//!
//! #[nalfecs::object(container_name = "BallContainer")]
//! pub struct Ball {
//!     #[track_changes]
//!     position: Position,
//!     sprite: Sprite,
//! }
//! # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
//! # container.deferred(|deferred| {
//! #     let _ = deferred.add(Ball { position: Position(0.0), sprite: Sprite(0) });
//! # });
//!
//! // Moves the balls. A tracked component is written through `change()` or
//! // `set()`, which record the change; reading does not.
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<track mut Position>));
//! let mut view = container.lock_view(&movement);
//! for (_index, mut position) in nalfecs::container_iter!(<track mut Position>, &mut view) {
//!     if position.0 < 10.0 {
//!         position.change().0 += 1.0;
//!     } else {
//!         position.set(Position(0.0));
//!     }
//! }
//! drop(view);
//!
//! // Redraws only the balls that moved since the last redraw.
//! let mut last_redraw = ChangeTick::START;
//! let redraw = container.view_descriptor(nalfecs::type_descriptors!(<changed Position, Sprite>));
//! let mut view = container.lock_view(&redraw).with_since(last_redraw);
//! for (_index, position, sprite) in nalfecs::container_iter!(<changed Position, Sprite>, &mut view) {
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
//!   # use nalfecs::{ChangeTick, Container, ObjectContainer};
//!   # pub struct Position(pub f32);
//!   # #[nalfecs::object(container_name = "BallContainer")]
//!   # pub struct Ball { position: Position }
//!   # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
//!   // Sets up each new ball once: `added` selects the balls added since the
//!   // last look.
//!   let new_balls = container.view_descriptor(nalfecs::type_descriptors!(<added, Position>));
//!   let mut last_look = ChangeTick::START;
//!
//!   container.deferred(|deferred| {
//!       let _ = deferred.add(Ball { position: Position(0.0) });
//!   });
//!   let mut view = container.lock_view(&new_balls).with_since(last_look);
//!   assert_eq!(nalfecs::container_iter!(<added, Position>, &mut view).count(), 1);
//!   last_look = view.change_tick();
//!   drop(view);
//!
//!   // Nothing was added since.
//!   let mut view = container.lock_view(&new_balls).with_since(last_look);
//!   assert_eq!(nalfecs::container_iter!(<added, Position>, &mut view).count(), 0);
//!   ```
//! - A tracked component is written only through the [`Mut`] that
//!   `track mut A` yields: [`Mut::change`] gives a mutable reference and
//!   [`Mut::set`] replaces the value, both recording the change. Reading
//!   through it (`position.0`) does not. Plain `mut A` on a tracked component
//!   panics, since its writes would go unrecorded.
//! - Components that are not tracked cost nothing extra. `changed A` on one
//!   panics, saying to mark it `#[track_changes]`.
//! - The ticks follow the order in which the views held the locks, so a
//!   reader that keeps its last tick never misses a change, even from other
//!   threads.
//! - `changed` and `added` cannot report removed objects; subscribe to
//!   removals for those (see [Removed objects](#removed-objects)).
//!
//! ## Removed objects
//!
//! [`Container::subscribe_to_removals`] takes a read-only view descriptor
//! (one that writes does not compile) and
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
//! # use nalfecs::{Container, ObjectContainer};
//! # pub struct Position(pub f32);
//! # #[nalfecs::object(container_name = "BallContainer")]
//! # pub struct Ball { position: Position }
//! # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
//! let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
//! let mut removals = container.subscribe_to_removals(&positions);
//!
//! let remove_a_ball = |at: f32| {
//!     let ball = container.deferred(|deferred| deferred.add(Ball { position: Position(at) }).unwrap());
//!     container.deferred(|deferred| {
//!         deferred.remove::<Ball>(ball);
//!     });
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
//! # use nalfecs::{Container, ObjectContainer};
//! # pub struct Position(pub f32);
//! # #[nalfecs::object(container_name = "BallContainer")]
//! # pub struct Ball { position: Position }
//! let new_container = || Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
//! let container = new_container();
//! let add = |at: f32| container.deferred(|deferred| deferred.add(Ball { position: Position(at) }).unwrap());
//!
//! let first = add(1.0);
//! let second = add(2.0);
//! container.deferred(|deferred| {
//!     deferred.remove::<Ball>(first);
//! });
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
//! // Another `Container` does not take it.
//! let other = new_container();
//! assert!(!other.deferred(|deferred| deferred.remove::<Ball>(second)));
//! ```
//!
//! # Concurrency
//!
//! [`Container`] is cheap to clone and can be shared between threads. Views
//! of different components do not wait for each other, and views reading the
//! same components share them. Applying the operations of deferred scopes
//! needs every lock of the object types they change; it is only tried, so a
//! view keeps them pending instead of being waited for. If views keep
//! overlapping, [`Container::apply_pending`] waits in line for the locks.
//!
//! So keep views short-lived, inside a scope or not: while a view holds an
//! object type, the adds and removes of every scope changing it stay
//! pending, and pile up. [`Container::pending_operations`] counts them.
//!
//! Each component a view locks costs one lock. Where one thread does many
//! short accesses, [`Container::with_world`] takes every lock once instead,
//! and the views of its [`World`] take none; other threads wait for it
//! meanwhile.
//!
//! All locks are taken in one fixed order, so threads cannot deadlock each
//! other. A thread can still deadlock itself: by locking a view, or calling
//! [`Container::apply_pending`], while it holds a view. Both panic instead
//! (in every build). Use [`Container::try_lock_view`], which never waits.
//!
//! In async code, [`Container::deferred_async`] ends its scope the same way,
//! without blocking the executor.
//!
//! ```
//! # use nalfecs::{Container, ObjectContainer};
//! # pub struct Position(pub f32);
//! # pub struct Velocity(pub f32);
//! # #[nalfecs::object(container_name = "BallContainer")]
//! # pub struct Ball { position: Position, velocity: Velocity }
//! # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
//! let ball = || Ball { position: Position(0.0), velocity: Velocity(1.0) };
//! let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
//!
//! // Threads share the container: one moves the balls while another adds
//! // some. Adds that a view keeps pending are applied by a later access.
//! std::thread::scope(|scope| {
//!     scope.spawn(|| {
//!         let mut view = container.lock_view(&movement);
//!         for (_index, position, velocity) in
//!             nalfecs::container_iter!(<mut Position, Velocity>, &mut view)
//!         {
//!             position.0 += velocity.0;
//!         }
//!     });
//!     scope.spawn(|| {
//!         container.deferred(|deferred| {
//!             let _ = deferred.add(ball());
//!         });
//!     });
//! });
//!
//! // Async tasks too; a clone shares the same objects.
//! # tokio::runtime::Runtime::new().unwrap().block_on(async {
//! let task = tokio::spawn({
//!     let container = container.clone();
//!     async move {
//!         container
//!             .deferred_async(async |deferred| {
//!                 let _ = deferred.add(ball());
//!                 tokio::task::yield_now().await;
//!             })
//!             .await;
//!     }
//! });
//! task.await.unwrap();
//! # });
//!
//! // Waits in line until everything committed is applied.
//! container.apply_pending();
//! assert_eq!(container.component_iter::<Position, _>(|positions| positions.count()), 2);
//! ```
//!
//! ## Exclusive access
//!
//! A view locks each of its components, so many short views (one per
//! lookup, say) spend most of their time locking. [`Container::with_world`]
//! takes every lock once, for one thread, and calls a function with a
//! [`World`]: its views ([`World::view`]) take no lock and, for one object
//! type with up to 4 components, allocate nothing, however many are made.
//! Meanwhile, the views of other threads wait; adds and removes can still be
//! queued, and are applied once the world is released.
//!
//! ```
//! # use nalfecs::{Container, ObjectContainer, ObjectIndex};
//! pub struct Health(pub i32);
//!
//! #[nalfecs::object(container_name = "EnemyContainer")]
//! pub struct Enemy {
//!     health: Health,
//! }
//!
//! let container = Container::new([Box::new(EnemyContainer::new()) as Box<dyn ObjectContainer>]);
//! let enemies: Vec<ObjectIndex> = container.deferred(|deferred| {
//!     (0..3).map(|_| deferred.add(Enemy { health: Health(10) }).unwrap()).collect()
//! });
//! // Who is hit, and how hard: one lookup each.
//! let attacks = [(enemies[0], 4), (enemies[2], 10), (enemies[0], 4)];
//!
//! let health = container.view_descriptor(nalfecs::type_descriptors!(<mut Health>));
//! container.deferred(|deferred| {
//!     container.with_world(|world| {
//!         for (enemy, damage) in attacks {
//!             // A view per lookup costs no lock.
//!             let mut view = world.view(&health);
//!             let (health,) = nalfecs::container_get!(<mut Health>, &mut view, enemy).unwrap();
//!             health.0 -= damage;
//!             if health.0 <= 0 {
//!                 // Applied when the scope ends, after the world is released.
//!                 deferred.remove::<Enemy>(enemy);
//!             }
//!         }
//!     });
//! });
//!
//! let mut left: Vec<i32> = container.component_iter::<Health, _>(|healths| healths.map(|h| h.0).collect());
//! left.sort_unstable();
//! assert_eq!(left, [2, 10]);
//! ```
//!
//! The `world` example in the repository (`cargo run --example world`)
//! combines both kinds of access: an ordinary view to move objects, and a
//! world for the lookups between them.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

// Lets code generated by the macros name this crate `::nalfecs` from inside it.
extern crate self as nalfecs;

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
mod deferred;
mod inline_vec;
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
mod world;
mod would_block;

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
pub use deferred::*;
pub use missing_container_for_object_type::{MissingContainerForObjectType, ObjectNotAdded};
/// Makes a struct an object: each of its named fields is a component.
///
/// Generates, next to the struct:
/// - the object container type named by `container_name`, with the struct's
///   visibility and generic parameters, and a `new()` function. Hand it to
///   [`Container::new`].
/// - an [`Object`] implementation for the struct.
///
/// # Arguments
///
/// - `container_name = "BallContainer"`, or `container_name = BallContainer`
///   (required): the name of the generated container type.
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
/// #[nalfecs::object(container_name = "BallContainer")]
/// pub struct Ball {
///     position: Position,
///     velocity: Velocity,
/// }
///
/// // Generic objects: each instantiation is its own object type.
/// #[nalfecs::object(container_name = "MarkerContainer")]
/// pub struct Marker<T> {
///     position: Position,
///     label: T,
/// }
///
/// let container = nalfecs::Container::new([
///     Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
///     Box::new(MarkerContainer::<&'static str>::new()) as Box<dyn nalfecs::ObjectContainer>,
///     Box::new(MarkerContainer::<u32>::new()) as Box<dyn nalfecs::ObjectContainer>,
/// ]);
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

/// The components a view needs, and how, for
/// [`Container::view_descriptor`]: its component list.
///
/// `type_descriptors!(<A, mut B, ?C, ?mut D>)` reads `A`, writes `B`, and
/// optionally reads `C` and writes `D` (see [`OptionalRead`]). It is a
/// [`ComponentList`] of [`component_list!`]`(<A, mut B, ?C, ?mut D>)`, the
/// type the view descriptor and its views carry. It accepts the same lists
/// as the other macros: `changed A` reads `A`, `track mut A` writes it, and
/// `added` is not part of it. Lists can be of any length.
///
/// # Compile errors
///
/// - An empty list.
/// - A component type listed twice under the same name (twice under
///   different names, like a type alias, makes
///   [`Container::view_descriptor`] panic).
///
/// ```
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object(container_name = "BallContainer")]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = nalfecs::Container::new([
/// #     Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
/// # ]);
/// let movement = container.view_descriptor(nalfecs::type_descriptors!(<
///     mut Position,
///     Velocity,
/// >));
///
/// let mut view = container.lock_view(&movement);
/// for (_index, position, velocity) in nalfecs::container_iter!(<mut Position, Velocity>, &mut view) {
///     position.0 += velocity.0;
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
/// # use nalfecs::{Container, ObjectContainer};
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object(container_name = "BallContainer")]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
/// type Movement = nalfecs::component_list!(<mut Position, Velocity>);
///
/// fn movement(view: &mut nalfecs::ComponentView<'_, Movement>) {
///     for (_index, position, velocity) in nalfecs::container_iter!(<mut Position, Velocity>, view) {
///         position.0 += velocity.0;
///     }
/// }
///
/// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
/// movement(&mut container.lock_view(&view_desc));
/// ```
pub use nalfecs_macros::component_list;

/// Iterates every object of a [`ComponentView`], with its index.
///
/// `container_iter!(<A, mut B>, &mut view)` yields `(ObjectIndex, &A, &mut
/// B)`. List the components like the view descriptor's
/// [`type_descriptors!`], in the same order: with `mut` where it writes, and
/// `?` where it asked for an optional one: `?C` yields `Option<&C>`, `?mut
/// D` yields `Option<&mut D>`. Another list is a compile error (a mismatched
/// [`ComponentView`] type).
///
/// For [change detection](crate#change-detection): `changed A` yields `&A`,
/// only for the objects whose `A` changed after the view's
/// [`ComponentView::with_since`] tick; `added` (without a type, and
/// without a place in the tuple) keeps only the objects added after it;
/// `track mut A` (or `?track mut A`) yields a [`Mut<A>`](Mut), which reads
/// like `&A` and writes through [`Mut::change`] and [`Mut::set`], recording
/// the change.
///
/// ```
/// # use nalfecs::{Container, ObjectContainer};
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object(container_name = "BallContainer")]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
/// # container.deferred(|deferred| {
/// #     let _ = deferred.add(Ball { position: Position(0.0), velocity: Velocity(1.0) });
/// # });
/// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
/// let mut view = container.lock_view(&view_desc);
/// for (index, position, velocity) in nalfecs::container_iter!(<mut Position, Velocity>, &mut view) {
///     position.0 += velocity.0;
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
/// ```
/// # use nalfecs::{Container, ObjectContainer};
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object(container_name = "BallContainer")]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
/// # let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
/// let mut view = container.lock_view(&view_desc);
/// nalfecs::container_iter!(<mut Position, Velocity>, &mut view).for_each(
///     |(_index, position, velocity)| position.0 += velocity.0,
/// );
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
/// `container_get!(<A, mut B>, &mut view, object_index)` returns
/// `Option<(&A, &mut B)>`: `None` if the object does not exist (anymore), or
/// is not in the view. List the components like for [`container_iter!`]; an
/// optional component `?C` is an `Option<&C>` in the tuple, and `track mut
/// A` a [`Mut<A>`](Mut). `changed` and `added` are not allowed: they select
/// objects to iterate.
///
/// ```
/// # use nalfecs::{Container, ObjectContainer};
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object(container_name = "BallContainer")]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
/// let ball = container.deferred(|deferred| {
///     deferred.add(Ball { position: Position(1.0), velocity: Velocity(0.0) }).unwrap()
/// });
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
/// `object_container_iter!(<A, mut B>, object_container_view)` yields
/// `(&A, &mut B)`, without indices. List the components like for
/// [`container_iter!`]: the same entries are accepted, `?`, `changed`,
/// `added` and `track mut` included. `changed` and `added` compare with the
/// view's [`ObjectContainerView::since`] tick.
///
/// ```
/// # use nalfecs::{Container, ObjectContainer};
/// # pub struct Position(pub f32);
/// # #[nalfecs::object(container_name = "BallContainer")]
/// # pub struct Ball { position: Position }
/// # let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
/// let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Position>));
/// let mut view = container.lock_view(&view_desc);
/// for object_container_view in view.object_container_views_mut() {
///     for (position,) in nalfecs::object_container_iter!(<mut Position>, object_container_view) {
///         position.0 = 0.0;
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
/// Option<&B>)`: the object's former index and its components. Like a view,
/// it covers the objects that have every non-optional component, and yields
/// `None` for an optional one they do not have. The components need not be
/// the ones of the subscription's view descriptor, which only selects the
/// object types.
///
/// Removed objects can only be read: `mut`, `track mut`, `changed` and
/// `added` are compile errors.
///
/// ```
/// # use nalfecs::{Container, ObjectContainer};
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object(container_name = "BallContainer")]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # #[nalfecs::object(container_name = "WallContainer")]
/// # pub struct Wall { position: Position }
/// # let container = Container::new([
/// #     Box::new(BallContainer::new()) as Box<dyn ObjectContainer>,
/// #     Box::new(WallContainer::new()) as Box<dyn ObjectContainer>,
/// # ]);
/// let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
/// let mut removals = container.subscribe_to_removals(&positions);
/// let (ball, wall) = container.deferred(|deferred| {
///     let ball = deferred.add(Ball { position: Position(1.0), velocity: Velocity(2.0) });
///     let wall = deferred.add(Wall { position: Position(3.0) });
///     (ball.unwrap(), wall.unwrap())
/// });
/// container.deferred(|deferred| {
///     deferred.remove::<Ball>(ball);
///     deferred.remove::<Wall>(wall);
/// });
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
/// # let other = container.deferred(|deferred| deferred.add(Wall { position: Position(4.0) }).unwrap());
/// # container.deferred(|deferred| { deferred.remove::<Wall>(other); });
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
pub use world::World;
pub use would_block::*;

#[doc(hidden)]
#[path = "private.rs"]
pub mod __private;

// Runs the README's examples as doc-tests, so they stay correct.
#[cfg(doctest)]
#[doc = include_str!("../../README.md")]
struct ReadmeExamples;

/// Compiles and runs the README's examples as doc tests, so they cannot go
/// out of date. Only in this workspace: a packaged crate has its README
/// elsewhere, but its doc tests are not run.
#[doc = include_str!("../../README.md")]
#[cfg(doctest)]
pub struct ReadmeDoctests;
