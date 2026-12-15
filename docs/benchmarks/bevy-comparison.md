# nalfecs compared with bevy_ecs

Measured on 2026-12-15 on the development machine (Windows 11), single
threaded, release builds: nalfecs at commit `3102703`, bevy_ecs 0.20.1. The
benchmark project is outside the repository, so bevy_ecs is not a dependency
of nalfecs.

> **Out of date for the arrows workload.** Commit `00b8f24`, after these
> measurements, made `container_iter!(...).for_each(...)` call the loop body
> directly. Before it, a body that looks up other objects made `for_each`
> slower than a `for` loop, which is what the arrows workload below shows;
> since then `for_each` is the fast way there too. The arrows numbers, and
> the advice to iterate such loops with `for`, are not measured again yet.
> The other workloads do not look up objects inside `for_each`.

## Method

The same workloads are written for both libraries, with the same component
types (`Pos`, `Vel`, `Kind`, each one `f32`), the same object counts, and the
same 1000 pseudo-random lookups. Each workload ran in 3 separate runs, with
criterion (1 s warm-up, 3 s measurement); the tables show the median of the
3 runs. The runs agreed within a few percent.

For the change detection workload, both libraries were first checked to find
exactly the changed objects, before timing.

The arrows workload iterates one kind of object while looking up another:
1000 arrows, each looking up its target among 100,000 objects and writing
it. In nalfecs the arrows and their targets are two views locked together
(`container.lock_view((&arrows, &targets))`), iterated with
`container_iter!(...).for_each(...)`; in bevy_ecs they are two queries of one
system, iterated with a `for` loop.

## Results

| Workload | nalfecs | bevy_ecs | Faster |
|---|---|---|---|
| Iterate 3 components (read 2, write 1), 1000 objects | 0.51 µs | 1.16 µs | nalfecs, 2.3× |
| Iterate 3 components (read 2, write 1), 100,000 objects | 39.0 µs | 121.9 µs | nalfecs, 3.1× |
| Write 1 component, 100,000 objects | 6.5 µs | 63.4 µs | nalfecs, 9.8× |
| 1000 lookups among 100,000, one view / one query | 5.5 µs | 6.9 µs | nalfecs, 1.3× |
| 1000 lookups among 100,000, a view per lookup / `World::get` | 127 µs | 12.2 µs | bevy_ecs, 10× (see below) |
| 1000 arrows hit their targets among 100,000 | 8.6 µs | 5.3 µs | bevy_ecs, 1.6× (see below) |
| Add 1000 objects, then remove them | 76.6 µs | 53.9 µs | bevy_ecs, 1.4× |
| Change 1000 of 100,000, then find the changed ones | 29.1 µs | 45.6 µs | nalfecs, 1.6× |

## Changes since the previous comparison

The previous comparison (2026-12-14, commit `7ea87ad`) measured lookups
through one view at 8.0 µs, 1.3× slower than bevy_ecs. Since then a view's
parts hold their component containers already cast to their types, so a
lookup no longer checks the type of each component: lookups through one view
take 5.5 µs and are now faster than bevy_ecs. A view per lookup got about 10%
slower (146 µs before, with one disturbed run; 116 µs measured just before
the change), as each new view now casts its guards once when it is locked.

bevy_ecs's iteration numbers are about 20% higher than on 2026-12-14 with the
same bevy_ecs version, so part of the difference between the two days is the
machine, not the libraries.

## What the numbers mean

**Iteration and writing are where nalfecs is fastest, mostly because of
change detection.** bevy_ecs tracks changes of every component: writing
through its `Mut` also records a change tick per component, and the loop
checks and stores it. nalfecs only does that for components marked
`#[track_changes]`; untracked components are plain slices, which the
compiler can vectorise. The 9.8× for writing one component is mostly that
difference. A tracked component in nalfecs (`track mut`) would pay a similar
cost.

**Lookups by index are 1.3× faster in nalfecs, when one view or query is
reused.**

**Iterating while looking up is 1.6× faster in bevy_ecs in this workload,
because of how nalfecs iterates.** The same 1000 lookups take about 5 µs in
nalfecs inside a `for` loop over `container_iter!`, or part by part with
`object_container_iter!`, which would make the two libraries about equal.
Inside `container_iter!(...).for_each(...)` they take about 8.6 µs: with a
lookup in the loop body, the compiler optimises `for_each` over the view's
parts worse than a `for` loop, the opposite of plain iteration, where
`for_each` is the faster one. Locking both views costs about 0.35 µs of it.

**A view per lookup is not the same thing as `World::get`.** nalfecs takes
the locks of the object type for every view, so that other threads can work
with the same container at the same time; that costs about 125 ns per lookup.
`World::get` takes no lock: it needs `&World` or `&mut World`, so nothing else
can change the world meanwhile, which is how bevy keeps it safe. In nalfecs,
reuse one view for many lookups when possible, and lock views together
(`Container::lock_view` with a tuple of descriptors) to look up one kind of
object while iterating another.

**Adding and removing is 1.4× faster in bevy_ecs.** nalfecs queues the
operations in deferred scopes and applies them when the object type is free
(so they can be queued while other threads iterate), and reserves indices
that stay valid; bevy_ecs changes the world directly, through `&mut World`.

**Change detection is 1.6× faster in nalfecs** in this workload: both write
1000 components and then find them among 100,000.

## What this comparison does not cover

- **Multiple threads.** bevy_ecs runs systems in parallel through its
  scheduler, which decides from their declared access which may run at the
  same time. nalfecs lets any thread lock views directly. Comparing them
  fairly would need the same small game written for both.
- **Systems, commands and queries with filters** beyond `Changed`: bevy's
  `Commands`, archetype changes (adding a component to an existing entity,
  which nalfecs does not support: object types are fixed), relationships,
  resources and events have no counterpart in nalfecs.
- **Different hardware.** All numbers are from one machine.

## Summary

nalfecs is 2–10× faster at iterating and writing components that are not
change-tracked, 1.6× faster at the change detection workload, and 1.3× faster
at lookups through one view. bevy_ecs is 1.4× faster at adding and removing,
1.6× faster at the arrows workload as nalfecs iterates it with `for_each`
(about equal with a `for` loop), and much faster at single lookups, because
nalfecs locks for concurrent access where bevy_ecs relies on exclusive access
to the world.
