# nalfecs

Structure-of-arrays storage for game objects, built for concurrent access.

Mark a struct with `#[nalfecs::object]` and each of its fields becomes a
*component*. Instead of storing whole objects, nalfecs stores every component
type in its own dense array, so iterating one component touches only that
component's memory. Systems lock just the components they need, for reading or
for writing, and many threads can work on different components (or read the
same ones) at the same time.

## Features

- **Dense storage.** Components live in plain arrays, with no gaps: removing an
  object moves the last one into its place. Iterating costs as much as the
  number of objects, however many were removed before.
- **Fine-grained locking.** A view locks only the components it needs. Views of
  different components run in parallel; views reading the same components
  share them.
- **No forgotten changes.** Objects are added and removed in deferred scopes,
  and the changes are committed when the scope ends, so they cannot be
  forgotten. They are applied right away, or, if a view is in the way, by the
  next access. Neither queuing nor ending a scope waits for a view, so changes
  can be queued while iterating.
- **Compile-time safety.** Component references cannot outlive their locks or
  alias each other: the borrow checker rejects it. A view's component list is
  part of its type, so a macro whose list does not match the view's does not
  compile.
- **No silent deadlocks.** Locks are taken in a fixed order, so threads cannot
  deadlock each other, and a thread that would deadlock itself panics instead.
  Tasks can hold views across `.await`s, so they can wait for each other in a
  cycle: the one that would close it panics instead. (Tasks are told apart by
  their waker, so the branches of a `join!` or `select!` count as one task.)
- **Async and web support.** Scopes end without waiting for locks or spawning
  threads, so `Container::deferred_async` never blocks the executor and works
  in the browser. `Container::lock_view_async` waits for locks by yielding
  to the executor, so tasks can hold views across `.await`s, even several
  tasks on one thread.
- **Stable indices.** An object's index stays valid while the object exists, and
  finds nothing once it is removed, even if its slot is reused.
- **Optional components.** `<Position, ?Velocity>` covers every object with a
  position, and yields `Option<&Velocity>`, `None` for those without one.
- **Change detection.** Mark a component `#[track_changes]`, and
  `<changed Position>` iterates only the objects whose position changed since
  your last look, and `<added, Position>` only the objects added since.
  Untracked components cost nothing extra.
- **Removal events.** Subscribe with a read-only view descriptor, and receive
  every removed object it covers, shared between the subscribers and dropped
  once all of them are done with it; `drain()` or `recv().await`, and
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

// Objects are added (and removed) in a deferred scope, and appear when it ends.
let ball = container.deferred(|deferred| {
    deferred
        .add(Ball { position: Position(0.0), velocity: Velocity(2.0) })
        .expect("the container stores balls")
});

// A view locks components: here positions for writing and velocities for
// reading, in every object type that has both.
let movement = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
let mut view = container.lock_view(&movement);
for (_index, position, velocity) in nalfecs::container_iter!(<mut Position, Velocity>, &mut view) {
    position.0 += velocity.0;
}

// One object, by its index.
let (position, _velocity) =
    nalfecs::container_get!(<mut Position, Velocity>, &mut view, ball).unwrap();
assert_eq!(position.0, 2.0);
drop(view);

container.deferred(|deferred| {
    assert!(deferred.remove(ball));
});
```

Objects can also be removed while iterating: the removal is queued, and applied
when the scope ends if the view is dropped by then, so lock it inside the scope:

```rust
use nalfecs::Container;

pub struct Health(pub i32);

#[nalfecs::object]
pub struct Enemy {
    health: Health,
}

let container = Container::builder().with::<Enemy>().build();
container.deferred(|deferred| {
    deferred.add(Enemy { health: Health(0) }).unwrap();
    deferred.add(Enemy { health: Health(5) }).unwrap();
});

let healths = container.view_descriptor(nalfecs::type_descriptors!(<Health>));
container.deferred(|deferred| {
    for (index, health) in nalfecs::container_iter!(<Health>, healths, container) {
        if health.0 <= 0 {
            deferred.remove(index);
        }
    }
});
assert_eq!(container.component_iter::<Health, _>(|healths| healths.count()), 1);
```

## Documentation

The API documentation explains every concept with tested examples: objects,
adding and removing, views, indices, change detection, removal events, and
the locking rules. Build it with:

```sh
cargo doc --open -p nalfecs
```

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
