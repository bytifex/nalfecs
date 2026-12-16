# Deferred writes: read-only views, writes that apply later

Status: implemented.

## Why

Tasks lock views with `Container::lock_view_async`, which can only *try*
locks: it never waits in a lock's queue. A blocking writer (`lock_view` with
`mut` components) marks the lock as wanted, and parking_lot then keeps new
readers out until the writer had its turn. A task cannot do that. Once
readers overlap, there is never a moment without one, and an async writer
never gets in. Measured: with 4 threads reading in a loop, a blocking writer
got the lock within 0.5 ms; an async writer did not get it within 3 seconds,
in any of 3 runs.

Adds and removes have the same weakness: they are applied by a try, whenever
an object type happens to be free.

The fix changes the style of writing. Views only read. A write is *queued*
on the component it changes, and applied between two accesses of its object
type; new readers wait for the queued writes before they start. A queued
write holds no lock and waits for nothing, so it cannot starve, and it
cannot be part of a deadlock either.

## The style

```rust
// Views read. Locking them together is always allowed.
let (projectiles, targets) = container.lock_view((&projectiles_view, &victims));
for (projectile, position, velocity, target, damage, lifetime) in
    nalfecs::container_iter!(<Position, Velocity, Target, Damage, Lifetime>, &mut projectiles)
{
    let Some((target_position, health)) =
        target.0.and_then(|t| nalfecs::container_get!(<Position, Health>, &mut targets, t))
    else {
        projectile.remove_later();
        continue;
    };
    let (direction, distance) = towards(*position, *target_position, PROJECTILE_SPEED);
    if distance < HIT_RADIUS {
        projectile.remove_later();
        let damage = damage.0;
        // Applied to the health as it is then, not as this loop saw it.
        health.update_later(move |health| health.0 -= damage);
    } else if lifetime.0 == 0 {
        projectile.remove_later();
    } else {
        velocity.set_later(direction);
    }
}
// Dropping the views queues their writes and removals.
```

Objects are added with `container.add_later(object)`, which returns the new
object's index right away. Deferred scopes (`Container::deferred`,
`Container::deferred_async`, `Deferred`) are gone.

## API

### Views read

`Container::lock_view`, `try_lock_view`, `lock_view_async` and
`lock_view_for_object` take read-only view descriptors: `mut` and
`track mut` in their component lists do not compile. `changed`, `added` and
`?` stay.

Iterating a view (`container_iter!`, `container_get!`,
`object_container_iter!`) yields handles instead of references:

- `ObjectRef<'v>` for the object: `index()` gives its `ObjectIndex`, and
  `remove_later()` queues its removal. It is `Copy`, and compares and hashes
  like its index.
- `ComponentRef<'v, T>` for each component: it dereferences to `&T`, and
  has `set_later(value)` and `update_later(closure)`. Like `&T`, it is
  `Copy` and compares with whatever `T` compares with; `.get().clone()`
  clones the component.

Neither method returns anything. A write to an object that is removed by the
time the write is applied is dropped.

### Writing

- `component.set_later(value)` replaces the component's value.
- `component.update_later(|component| ...)` runs the closure on the
  component's value *as it is when the write is applied*. Use it whenever
  the new value depends on the old one: two `set_later`s computed from the
  same old value lose one of the changes (two hits of 3 on a health of 10
  leave 7, not 4). The closure is `FnOnce(&mut T) + Send + 'static`.

One method cannot take both a value and a closure: an impl for "any `T`"
and an impl for "any `FnOnce(&mut T)`" conflict (E0119), because the
compiler cannot rule out a type that is both.

### Adding and removing

- `container.add_later(object) -> Result<ObjectIndex, ObjectNotAdded<T>>`
  reserves the index and queues the add.
- `object.remove_later()` on an `ObjectRef`, and
  `container.remove_later(index)` for an index without a view.

### Bulk updates

`container.update_all_later(&desc, |(object, a, mut b)| ...)` queues one
closure, applied to every object of the object types `desc` covers when
their queues are applied, as a loop over their components. It gets the
object's index, the components it reads as `&A`, and those it writes as
`Mut<A>`: a tracked component is recorded as changed only if the closure
writes it (`Mut::change`, `Mut::set`), and `Mut::set_if_changed` records it
only if the value differs. It applies to the objects that exist when it is
applied, after the operations queued before it.

The closure is `Fn + Send + Sync + 'static`, shared between the object types
(one `Arc`, the only allocation), and runs under the object type's locks, so
it cannot look up other objects: what it needs from them is collected
before, and moved in. It is the way to write every object of a type without
waiting; the handles' `set_later` and `update_later` are for writes to a
few objects, decided elsewhere.

### The escape hatch: writing in place

`container.write(view_descs, |views| ...)` locks the views for writing,
waits for the locks like `lock_view`, and calls the closure. Component lists
may contain `mut` and `track mut`, and the macros yield `&mut T` (or `Mut`)
for them, as views did before: hot loops that write every object, like
movement, stay as fast as they were.

The views cannot be kept: the closure gets `&mut` to them, and they are
released when it returns. Inside, the rule that views locked together must
not write what another one uses still holds; read views never conflict.
`Container::component_mut` and `component_iter_mut` are such writes too.

## Semantics

### When writes are applied

A view buffers the writes and removals made through its handles, and
commits them to the container when it is dropped: its writes first, each
component's in the order they were made, then its removals. So an object
written and removed by one view is removed with the written values, which
its removal event shows. `add_later` and `remove_later` on the container commit right away.
Committed operations of an object type are kept in one queue, in commit
order, and applied together, as one batch, holding every lock of the object
type for writing.

Nobody waits to apply. Operations are applied by the next access of their
object type: whatever reads it applies them first, so nothing can see an
object type without its queued operations. Removals are also tried right
away, when a view is dropped and by `Container::remove_later`, if anyone
subscribes to removals of that type, so that they receive them as soon as
the object type is free. Then:

- **Threads** (`lock_view`, `container.write`, `component_iter`, ...)
  apply the queue of every object type they are about to lock, *waiting*
  for the locks to do so, before they lock anything. A waiting writer goes
  first in parking_lot, so this is guaranteed to get through. The thread
  holds no view while it waits (that is checked already), so it cannot
  deadlock on its own locks.
- **Tasks** (`lock_view_async`) try to apply the queue. If that fails, they
  do not take their read locks even if they are free: they wait until the
  queue is applied. The views keeping it from being applied wake them when
  dropped, and the last one to go lets the try succeed.
- `try_lock_view` tries to apply, and fails with `WouldBlock` if it cannot.

Neither side starves:

- Writers: once operations are queued, no new reader of the object type
  starts until they are applied, and the readers already in finish.
- Readers: a reader waits for the batch it found, not for operations queued
  after it arrived. A thread applies what is queued and then locks; a task
  remembers how many batches had been applied when it started waiting, and
  once that count moves on, it no longer waits for newer operations.

`Container::apply_pending` and `try_apply_pending` stay.

### What a view sees

A view sees the values as they were when it was locked. Its own writes are
not visible through it: they are applied after it is dropped, at the
earliest. Writes from two views to the same component are applied in the
order the views were dropped; `set_later`s replace each other (the last one
wins), `update_later`s each see the previous result.

### Change detection

A component marked `#[track_changes]` that is written by a queued write is
recorded as changed when the write is applied, with the tick of that batch.
`set_later` and `update_later` always count as a change. `changed A` and
`added` work as before. Writes in place (`container.write`) record their
changes as before: through `Mut`, or every component that
`component_iter_mut` hands out.

### Destructors and panics

Applying runs under the object type's locks; destructors do not. A value
replaced by `set_later` is kept and dropped after the locks are released,
like removed objects. An `update_later` closure that panics does not stop
the batch: the other operations are applied, and the first panic is resumed
once the locks are released.

### Deadlocks

Tasks holding views across `.await`s can still wait for each other through
the queues: a task holding a view of balls awaits a view of enemies, whose
queued writes wait for another task's view of enemies, which awaits a view
of balls, whose queued writes wait for the first task. The deadlock
detection counts a task waiting for a queue to be applied as waiting to
*write* every lock of that object type, so such cycles are found and panic,
as before. A thread applying a queue registers like any thread blocked on
its locks.

The closures of queued writes run while the applying thread holds every
lock of the object type for writing. Locking anything from one would wait
for itself, unseen by the detection (the thread holds no view), or break
the lock order. So the thread is marked while it applies, and every lock
taken then (a view, `write`, `apply_pending`, a try) panics instead. The
queue's mutex is only held to take the operations out and to put the list
back, not while they are applied: a closure can queue (`add_later`,
`remove_later`, `update_all_later`), and what it queues is applied by the
next batch. Destructors run once the locks are released, and may lock.

## Implementation

### Handles and buffers

Each part of a view (`ObjectContainerView`, one object type) gets a write
buffer per read component, `RefCell<ComponentWrites<T>>`, and one list of
removals. Empty buffers allocate nothing, so locking a view that writes
nothing allocates nothing, as before. Handles hold the component and a
reference to its buffer; views are not `Send`, so the `RefCell` is fine.

A write records its target as the object's index *and its position at the
time*. When the write is applied, if the object is still at that position
(no add or remove moved it), it is written without a lookup.

`ComponentWrites<T>` stores:

- the `set_later` values, as a `Vec<(target, T)>`;
- the `update_later` closures, **one typed list per closure type**: a loop
  calling `health.update_later(move |h| h.0 -= damage)` creates closures of
  one type, which go into one `Vec<(target, F)>`, stored inline. The lists
  are kept type-erased, found by the closure's `TypeId`. A call costs a push:
  no allocation per call, and no `unsafe`;
- a log of which list each write went to, so that writes are applied in the
  order they were made, across lists.

When the view is dropped, each non-empty buffer is boxed (one allocation
per written component and object type, not per write) and committed.

### Reusing the buffers

Each object type keeps a pool of emptied buffers: the per-component write
buffers (with their closure lists), the lists of removals, and the lists of
batches applied together; its queue keeps the list of removed objects. A
view takes a buffer at its first write (or removal) of a component, so a
view that writes nothing costs nothing more. After a batch is applied, once
the locks are released, its buffers are emptied (dropping the values they
replaced) and returned. A frame that queues the same amounts as the last one
allocates nothing (tested in `tests/allocations.rs`).

### Per component, not per object type

Each queued operation knows what it changes: adds and removes change which
objects there are; a batch of writes writes one component; a bulk update
writes some components and reads others. The queue keeps the union, as bits
per component (`QueueSummary`, in atomics, so checking takes no lock).

- A view waits only if the queued operations add or remove objects of an
  object type it covers, or write a component it reads. Readers of other
  components neither wait for the writes nor keep them from being applied.
- Applying takes one snapshot of the summary. If it adds or removes objects,
  it holds every lock of the object type and applies the whole queue, in
  order. Otherwise it holds the object positions for reading (other views
  keep theirs), the components written for writing, and those bulk updates
  read for reading, in the order views lock them, and applies the run of
  operations at the front of the queue those locks cover; what was queued
  meanwhile and needs more waits for the next apply.
- The deadlock detection registers exactly those locks, from the same
  snapshot: registering every lock of the object type would report cycles
  through components nobody waits for.

Writes queued before an add wait for the add: a reader that has to wait for
the add would otherwise read without it.

### The queue

`PendingOperation` (per object type, in `PendingQueue`) gets a third kind
next to `Add` and `Remove`: `Write(Box<dyn WriteBatch>)`. Applying a batch
finds its component container by type in the locked object
(`LockedObjects` gains a lookup by `TypeId`, generated by
`#[nalfecs::object]`), and writes each target. Replaced values and the
batch itself are dropped once the locks are released.

Object types count their applied batches (an `AtomicU64`), for the readers'
fairness above.

### What changes in the macros

`container_iter!`, `container_get!` and `object_container_iter!` yield
`ObjectRef` and `ComponentRef` for read components; `mut` components stay
`&mut T` and `Mut<T>`, which only `container.write` can produce. The
component list types gain the buffer per read component.

### What goes

- `Deferred`, `Container::deferred`, `Container::deferred_async`.
- `mut` and `track mut` in views from `lock_view`, `try_lock_view`,
  `lock_view_async` and `lock_view_for_object`; the three-argument
  `container_iter!(<...>, desc, container)` reads only.
- Writing through `lock_view_async` (async code writes with the handles).

## Plan

1. This note.
2. The implementation, with its tests: handles and buffers, queued writes,
   `add_later` and `remove_later`, readers applying or waiting, the
   deadlock detection for waiting on queues, `container.write`, read-only
   views; `Deferred` removed. Tests: the starvation experiment as a test
   (an async writer gets its write applied while threads read in a loop),
   readers are not starved by a stream of writes, lost updates do not happen
   with `update_later`, order of writes, panicking closures, destructors
   after the locks, change detection of queued writes.
3. Documentation, examples and benchmarks moved to the new style; the
   compile-fail tests regenerated.

## Limits

- A task holding a view across `.await`s delays every queued operation of
  that object type until it drops the view, and other readers wait with
  them. Keep views short, as before.
- `update_later` closures run on whichever thread applies the batch, under
  the object type's locks: keep them short.
- Queuing per object costs more than writing in place: about 20 ns per
  write, to record it and apply it. Measured (release,
  `cargo bench -- single_thread`), writing two components of every object
  of 75,000: 45-70 µs in place, 240-290 µs as a bulk update, about 3 ms
  through the handles; 1,000 lookups writing one component: 15 µs in place,
  35 µs through the handles. Hence bulk updates for loops that write every
  object, and the handles for a few objects.
- A view per lookup pays for applying the previous lookup's writes: about
  0.9 ms for 1,000, against 0.26 ms writing in place before. Lock the views
  once, and look up through them.
