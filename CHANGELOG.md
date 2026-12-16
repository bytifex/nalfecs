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

### Views

- Views lock only the components they need, in a fixed order, so threads
  cannot deadlock each other; a thread that would deadlock itself panics.
- A view's component list is part of its type: `container_iter!`,
  `container_get!` and `object_container_iter!` must use the same list as
  the view, or they do not compile. `component_list!` names the type.
- Optional components (`?A`).
- `Container::lock_view` also locks several views together
  (`container.lock_view((&arrows, &enemies))`), for iterating one while
  looking up objects of another; a thread holds only one view otherwise.
  The views may cover the same object types, sharing their locks, unless
  one writes a component another one uses there.
- `Container::lock_view_async` locks views in async code: it waits for
  the locks by yielding to the executor, never by blocking the thread, so
  tasks can hold views across `.await`s, even several tasks on one thread
  (single-threaded executors, the web), where `lock_view` panics. It takes
  one view descriptor, or a tuple of them; so does `try_lock_view`.
- Deadlocks of tasks holding views across `.await`s are found: tasks
  waiting for each other's views in a cycle, a task awaiting a view that
  conflicts with one it holds, or tasks and a thread acquiring a view
  waiting for each other. Whoever would close the cycle panics instead of
  waiting forever (`lock_view_async` in a task, `lock_view` or
  `apply_pending` in a thread). Tasks are told apart by their waker; tasks
  polled with a waker without data (`Waker::noop()`) are not checked.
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
  component list; written ones as `ComponentContainerMut`, which only reads
  until it is passed through the splitter's `untracked` or `tracked`.
  Written components are handed out as slices (or `Mut`s), never as the
  whole `ComponentContainer`, so they cannot be separated from their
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

- Objects are added and removed in deferred scopes (`Container::deferred`,
  `Container::deferred_async`), committed when the scope ends and applied as
  soon as their object type is free, without blocking.
- `Deferred::add` fails with `ObjectNotAdded`, which gives the object back,
  if the container does not store its type.
- `Deferred::remove` takes just the index, whatever the object's type.
- Locking a view applies the pending operations before taking any lock, so
  the destructors of removed components run while the thread holds none
  (unless it holds another view, which `try_lock_view` allows).
- `Container::pending_operations` counts the operations a view keeps from
  being applied.

### Change detection and removal events

- Change detection for components marked `#[track_changes]`: `changed A`,
  `track mut A` (written through `Mut`) and `added`. A tracked component
  cannot be written without recording the change:
  `Container::component_iter_mut` records every one it hands out as
  changed, and `Container::component_mut` the one it reaches.
- Removal events for read-only view descriptors:
  `Container::subscribe_to_removals`, read with `drain`, `recv().await` or
  `removed_iter!`.

### Platforms and safety

- Works in the browser (`wasm32-unknown-unknown`); needs Rust 1.95.
- The only `unsafe` code is the small buffer of `inline_vec`; the rest of
  the crate denies `unsafe`.
