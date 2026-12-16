# Changelog

All notable changes to nalfecs are recorded here. The project follows
[semantic versioning](https://semver.org/); before 1.0, a breaking change
increases the minor version (0.1 to 0.2).

## [Unreleased]

The first release.

### Storage

- Structure-of-arrays storage: `#[nalfecs::object]` stores each field of a
  struct (a component) in its own dense array, generic objects included.
  The generated container is named after the struct (`BallContainer` for
  `Ball`) unless `container_name` says otherwise.
- `Container::builder().with::<Ball>().with::<Wall>().build()` makes a
  container of the given object types; `Container::new` takes their
  containers.
- The public types implement `Debug`, the generated containers included,
  and view descriptors `Clone`.
- Object indices (`ObjectIndex`) stay valid while the object exists, and
  find nothing once it is removed, even if its slot is reused.

### Views and writes

- Views only read: `Container::lock_view`, `try_lock_view`,
  `lock_view_async` and `lock_view_for_object` take read-only view
  descriptors. Their macros hand out handles: `ObjectRef` for an object, and
  `ComponentRef` for a component, which reads like a reference.
- Writes are queued through the handles, and applied once the view is
  dropped: `ComponentRef::set_later` replaces a value, and
  `ComponentRef::update_later` runs a closure on the value as it is when the
  write is applied, so concurrent updates are never lost. Neither returns
  anything; a write to an object removed meanwhile is dropped. The closures
  of one closure type are stored in a list of their own, so a write costs a
  push, not an allocation.
- `Container::update_all_later` queues a bulk update: one closure, applied
  to every object of the object types a view descriptor covers, as a loop
  over their components, when their queue is applied. It gets read
  components as `&A` and written ones as `Mut<A>`, so a tracked component
  is recorded as changed only if the closure writes it;
  `Mut::set_if_changed` only if the value differs. One allocation, whatever
  the number of objects.
- Locking from the closure of `update_later` or `update_all_later`, which
  runs while its object type is locked for writing, panics instead of
  waiting for itself; queuing from it works, and is applied after it.
- The buffers of queued writes and removals are reused (a pool per object
  type), so a steady frame of queued writes, removals and adds allocates
  nothing.
- `Container::write` writes in place, right away: it locks the components a
  list marks `mut` (or `track mut`) for writing, and hands them out as
  `&mut` (or `Mut`) for the length of a closure.
  `Container::component_iter_mut` and `component_mut` write in place too.
- Neither writers nor readers starve, in threads or in async tasks: a view
  does not start while operations that change what it reads are queued
  (adds and removes of its object types, writes of its components), and a
  reader waits for the operations it found, not for those queued after.
- Queued writes couple readers and writers per component: applying writes
  holds the object positions for reading and only the components they
  write (and bulk updates read), so views of other components run
  meanwhile; adds and removes still hold the whole object type.
  Threads apply the queue waiting for the locks (a waiting writer goes
  first); tasks wait until it is applied. See
  `docs/design/deferred-writes.md`.
- Views lock only the components they need, in a fixed order, so threads
  cannot deadlock each other; a thread that would deadlock itself panics.
- A view's component list is part of its type: `container_iter!`,
  `container_get!` and `object_container_iter!` must use the same list as
  the view, or they do not compile. `component_list!` names the type.
- Optional components (`?A`).
- `Container::lock_view` also locks several views together
  (`container.lock_view((&arrows, &enemies))`), for iterating one while
  looking up objects of another; a thread holds only one view otherwise.
  The views may cover the same object types, sharing their locks.
  `Container::write` takes tuples too, as long as no view writes a
  component another one uses.
- `Container::lock_view_async` locks views in async code: it waits for
  the locks by yielding to the executor, never by blocking the thread, so
  tasks can hold views across `.await`s, even several tasks on one thread
  (single-threaded executors, the web), where `lock_view` panics. It takes
  one view descriptor, or a tuple of them; so does `try_lock_view`.
- Deadlocks of tasks holding views across `.await`s are found: tasks
  waiting for each other in a cycle, through operations queued on an object
  type another task's view holds, or through a thread writing in place.
  Whoever would close the cycle panics instead of waiting forever
  (`lock_view_async` in a task, `lock_view`, `write` or `apply_pending` in
  a thread). Tasks are told apart by their waker; tasks polled with a waker
  without data (`Waker::noop()`) are not checked.
- The macros take a view locked in their argument
  (`container_iter!(<A>, &mut container.lock_view(&desc))`): it lives as long
  as the statement using it.
- `container_iter!(<A>, desc, container)` locks the view itself, for the
  statement.
- Locking a view of one object type with up to 4 components allocates
  nothing, and neither do `Container::component_iter`, `Container::component`
  and `Container::component_mut` of a component that one object type has.
- A view's parts hold their component containers already cast to their
  types, so `container_get!` and the iterators reach a component without a
  type check (except a component that several views locked together read):
  `container_get!` is about twice as fast as with type-erased guards.
  `ObjectContainerView::split` returns the containers nested like the
  component list; in place, written ones as `ComponentContainerMut`, which
  only reads until it is passed through the splitter's `untracked` or
  `tracked`. Written components are handed out as slices (or `Mut`s), never
  as the whole `ComponentContainer`, so they cannot be separated from their
  objects.
- `container_iter!` knows its exact length (lists without `changed` and
  `added`), and `ComponentView::len` counts a view's objects.
- `Container::component` and `Container::component_mut` reach one object's
  component without a view descriptor, for occasional lookups.
- In hot loops, `container_iter!(...).for_each(...)` is about 3.5 times as
  fast as a `for` loop over it. Its `for_each` calls the loop body directly,
  so a body that looks up other objects stays inlined too (lists without
  `changed` and `added`).

### Adding and removing objects

- `Container::add_later` queues an add and returns the object's index
  right away; it fails with `ObjectNotAdded`, which gives the object back,
  if the container does not store its type.
- `ObjectRef::remove_later` removes an object of a view, and
  `Container::remove_later` an object by its index, whatever its type.
- Queuing never waits. Queued operations are applied in order, by the next
  access of their object type. Removals are also tried right away (when a
  view is dropped, and by `Container::remove_later`) if anyone subscribes to
  them, so removal events arrive as soon as the object type is free.
- Locking a view applies the queued operations before taking any lock, so
  the destructors of removed components (and of the values `set_later`
  replaced) run while the thread holds none (unless it holds another view,
  which `try_lock_view` allows).
- `Container::pending_operations` counts the operations waiting.

### Change detection and removal events

- Change detection for components marked `#[track_changes]`: `changed A`,
  `track mut A` (written in place through `Mut`) and `added`. Queued writes
  count as changes once applied. A tracked component cannot be written
  without recording the change:
  `Container::component_iter_mut` records every one it hands out as
  changed, and `Container::component_mut` the one it reaches.
- Removal events, subscribed with a view descriptor:
  `Container::subscribe_to_removals`, read with `drain`, `recv().await` or
  `removed_iter!`.

### Platforms and safety

- Works in the browser (`wasm32-unknown-unknown`); needs Rust 1.95.
- The only `unsafe` code is the small buffer of `inline_vec`; the rest of
  the crate denies `unsafe`.
