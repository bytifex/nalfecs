# nalfecs

Structure-of-arrays storage for game objects, built for concurrent access.

Mark a struct with `#[nalfecs::object]` and each of its fields becomes a
*component*. Instead of storing whole objects, nalfecs stores every component
type in its own dense array, so iterating one component touches only that
component's memory. Views lock just the components they need, and many threads
read them at the same time. Views only read: writes are queued on the
components they change, and applied between two accesses.

## Features

- **Dense storage.** Components live in plain arrays, with no gaps: removing an
  object moves the last one into its place. Iterating costs as much as the
  number of objects, however many were removed before.
- **Read-only views, writes that apply later.** Views only read, so they never
  conflict with each other. `set_later` and `update_later` on the components a
  view hands out queue writes, `remove_later` queues removals, and
  `Container::add_later` queues adds. Queued operations are applied between two
  accesses, and a view does not start while operations that change what it
  reads are queued, so neither writers nor readers starve, in threads or in
  async tasks. Writes only hold up readers of the components they write.
  `update_later` runs on the value as it is then, so concurrent updates are
  never lost.
- **Bulk updates.** `Container::update_all_later` queues one closure, applied
  to every object of the object types a view descriptor covers, as a loop over
  their components: one allocation, whatever the number of objects. A tracked
  component is marked changed only if the closure writes it.
- **Writing in place.** `Container::write` locks components for writing and
  hands them out as `&mut` for the length of a closure, when writes must be
  done right away.
- **No allocations in steady frames.** The buffers of queued writes and
  removals are reused, so a frame that writes, removes and adds the same
  amounts as the last one allocates nothing.
- **Compile-time safety.** Component references cannot outlive their locks:
  the borrow checker rejects it. A view's component list is part of its type,
  so a macro whose list does not match the view's does not compile.
- **No silent deadlocks.** Locks are taken in a fixed order, so threads cannot
  deadlock each other, and a thread that would deadlock itself panics instead.
  Tasks can hold views across `.await`s, so they can wait for each other in a
  cycle: the one that would close it panics instead. (Tasks are told apart by
  their waker, so the branches of a `join!` or `select!` count as one task.)
- **Async and web support.** Queuing never waits or spawns threads, and
  `Container::lock_view_async` waits for locks by yielding to the executor, so
  tasks can hold views across `.await`s, even several tasks on one thread, and
  it works in the browser.
- **Stable indices.** An object's index stays valid while the object exists, and
  finds nothing once it is removed, even if its slot is reused.
- **Optional components.** `<Position, ?Velocity>` covers every object with a
  position, and yields an `Option` for the velocity, `None` for those without
  one.
- **Change detection.** Mark a component `#[track_changes]`, and
  `<changed Position>` iterates only the objects whose position changed since
  your last look, and `<added, Position>` only the objects added since.
  Untracked components cost nothing extra.
- **Removal events.** Subscribe with a view descriptor, and receive every
  removed object it covers, shared between the subscribers and dropped once all
  of them are done with it; `drain()` or `recv().await`, and
  `removed_iter!(<Position, ?Velocity>, &removed)` reads them like a view.
- **Fixed object types, on purpose.** An object's components are the fields
  of its struct: unlike in an ECS, they are not added to or removed from a
  single object at runtime. In exchange, every component of an object type
  stays in one dense array, with no archetype moves. To change what an
  object has, replace it with an object of another type, or use an `Option`
  field.
- **Generic objects.** `Ball<T>` works; each instantiation is its own object
  type.

## Example

```rust
use nalfecs::Container;

pub struct Position(pub f32);
pub struct Velocity(pub f32);

// Generates `BallContainer`, which stores the components of `Ball`s.
#[nalfecs::object]
pub struct Ball {
    position: Position,
    velocity: Velocity,
}

// A `Container` stores the objects of the object types it is built with.
let container = Container::builder().with::<Ball>().build();

// Adding is queued; the index is known right away.
let ball = container
    .add_later(Ball { position: Position(0.0), velocity: Velocity(2.0) })
    .expect("the container stores balls");

// A view reads components, in every object type that has all of them.
let movement = container.view_descriptor(nalfecs::type_descriptors!(<Position, Velocity>));
let mut view = container.lock_view(&movement);
for (_ball, position, velocity) in nalfecs::container_iter!(<Position, Velocity>, &mut view) {
    // Applied once the view is dropped.
    position.set_later(Position(position.0 + velocity.0));
}
drop(view);

// One object, by its index.
assert_eq!(container.component::<Position, _>(ball, |position| position.0), Some(2.0));

container.remove_later(ball);
```

Objects can be removed while iterating, and writes can depend on the value
they change: `update_later` sees it as it is when the write is applied.

```rust
use nalfecs::Container;

pub struct Health(pub i32);

#[nalfecs::object]
pub struct Enemy {
    health: Health,
}

let container = Container::builder().with::<Enemy>().build();
container.add_later(Enemy { health: Health(0) }).unwrap();
container.add_later(Enemy { health: Health(5) }).unwrap();

let healths = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
for (enemy, health) in nalfecs::container_iter!(<Health>, healths, container) {
    if health.0 <= 0 {
        enemy.remove_later();
    } else {
        // Two of these in one loop take 2, not 1.
        health.update_later(|health| health.0 -= 1);
    }
}
assert_eq!(container.component_iter::<Health, _>(|healths| healths.map(|h| h.0).sum::<i32>()), 4);
```

Writes that every object gets by the same rule are one bulk update:

```rust
# use nalfecs::Container;
# pub struct Position(pub f32);
# pub struct Velocity(pub f32);
# #[nalfecs::object]
# pub struct Ball { position: Position, velocity: Velocity }
# let container = Container::builder().with::<Ball>().build();
let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
container.update_all_later(&movement, |(_ball, mut position, velocity)| {
    position.change().0 += velocity.0;
});
```

## Documentation

The API documentation explains every concept with tested examples: objects,
reading, writing, adding and removing, when operations are applied, indices,
change detection, removal events, and the locking rules. Build it with:

```sh
cargo doc --open -p nalfecs
```

The design of the queued writes is in
[docs/design/deferred-writes.md](docs/design/deferred-writes.md).

## Using it

nalfecs is in early development and not published on crates.io yet. Depend on
it from git:

```toml
[dependencies]
nalfecs = { git = "https://github.com/bytifex/nalfecs" }
```

It needs Rust 1.95 or newer.

Run the tests and the benchmarks with `cargo test` and `cargo bench`.

## License

MIT, see [LICENSE](LICENSE).
