# Benchmark results: one container-wide lock

Measured on 2026-12-15 on the development machine (Windows 11, release
builds). Compares `main` (commit `7ea87ad`: one lock per object type's
positions and per component) with the branch `container-lock` (uncommitted
at the time: one `RwLock` for the whole `Container`, shared by views that
only read, exclusive for views that write).

## Method

- nalfecs's own benchmarks (`nalfecs/benches/nalfecs.rs`): 6 rounds, the two
  builds alternating which runs first. Ratios compare the builds within each
  round.
- The comparison with bevy_ecs 0.20.1 (see `bevy-comparison.md`), built once
  against each nalfecs: 3 rounds, alternating.
- A small probe of the same loop written two ways, after the first results
  showed a slowdown the lock does not explain.

The computer was kept awake and idle.

## Results

### nalfecs's own benchmarks

| Benchmark | `main` | `container-lock` | Ratio (range) |
|---|---|---|---|
| lock a view per lookup, 1000 lookups | 127.0 µs | 98.2 µs | **0.77** (0.66–1.97) |
| one view, 1000 lookups (`container_get!`) | 6.49 µs | 75.65 µs | **11.4** (10.2–12.9) |
| `container_iter!`, 3 components, 1000 | 456 ns | 1.05 µs | **2.28** (1.99–2.37) |
| `container_iter!`, 3 components, 100,000 | 40.6 µs | 92.6 µs | **2.32** (2.11–2.45) |
| `container_iter!` after removing 90% | 5.27 µs | 12.06 µs | **2.28** (2.01–2.58) |
| `component_iter_mut`, 100,000 | 11.5 µs | 11.8 µs | 1.01 (0.95–1.15) |
| add 1000, then remove 1000 | 73.8 µs | 74.8 µs | 1.01 (0.94–1.06) |
| one add and remove per scope | 307 ns | 335 ns | 1.10 (noisy) |
| iterate C1 while 2 threads write C0 | 2.05 µs | 15.22 µs | **7.21** (6.30–8.23) |
| iterate C1 while 2 threads write C1 | 14.46 µs | 15.07 µs | 1.04 |
| iterate C1 while 2 threads add/remove, 1 per scope | 3.17 µs | 3.97 µs | 1.28 |
| iterate C1 while 2 threads add/remove, 100 per scope | 11.78 µs | 9.47 µs | 0.82 |
| iterate C1 alone | 1.58 µs | 1.52 µs | 0.97 |

### The same loop, written two ways

`<C0, mut C1, mut C2>` over 100,000 objects:

| Loop | `main` | `container-lock` |
|---|---|---|
| `container_iter!` | 50.4 µs | 121.2 µs |
| `for part in view.object_container_views_mut()` with `object_container_iter!` | 15.1 µs | 12.8 µs |

### Against bevy_ecs

| Workload | nalfecs `main` | nalfecs `container-lock` | bevy_ecs |
|---|---|---|---|
| a view per lookup / `World::get`, 1000 lookups | 132.8 µs | 97.7 µs | 11.8 µs |
| one view / one query, 1000 lookups | 7.1 µs | 78.2 µs | 6.3 µs |
| iterate 3 components, 100,000 | 30.7 µs | 71.3 µs | 102.4 µs |
| write 1 component, 100,000 | 5.7 µs | 6.2 µs | 60.4 µs |
| change 1000 of 100,000, find them | 29.6 µs | 93.9 µs | 45.0 µs |
| add 1000, then remove them | 68.0 µs | 69.1 µs | 50.4 µs |

## What the numbers mean

**The container-wide lock itself helps where expected.** Locking a view
per lookup is 23–26% faster (one lock instead of three), and the per-object
loop is about 15% faster (12.8 against 15.1 µs: no lock guards to go
through). Adding and removing is unchanged.

**It costs parallelism, as expected.** Iterating C1 while two threads write
C0 is 7.2× slower: before, those views did not overlap; now every writing
view waits for every other view. Where the views overlapped anyway (both
touch C1), nothing changes.

**Two large slowdowns come from the branch's implementation, not from the
lock**, and would need fixing before judging the design:

- **One view, many lookups: 11× slower.** `container_get!` now builds the
  object type's part of the view on every call, which allocates three small
  vectors per lookup; `main` builds the parts once, when the view is
  locked. The branch cannot keep them in the view, because they borrow the
  lock guard that the view owns; it would need to reuse a buffer, or build
  the part without allocating.
- **`container_iter!`: 2.3× slower.** The probe shows that the loop itself
  is faster on the branch; the slowdown is in how `container_iter!` chains
  the object types' parts with `flat_map`, which on the branch now yields
  owned parts.

**`container_iter!` is slow on `main` too: 3.3× slower than the same loop
written per part** (50.4 against 15.1 µs). Chaining the parts with
`flat_map` apparently stops the compiler from optimising the per-object
loop. This is independent of the lock design, and fixing it would make
`main`'s iteration benchmarks about 3× faster.

**Even with the container-wide lock, a view per lookup is 8× slower than
bevy's `World::get`** (97.7 against 11.8 µs). The lock was about a quarter
of the cost; the rest is setting up the view: allocations, the thread-local
deadlock bookkeeping, the check for pending operations, and sharing the
view descriptor's plan.

## After removing the per-lookup allocations

Measured on 2026-12-15 in the same way, after the branch stopped allocating
when it builds a view's part (the component containers of up to 8
components are kept inline, and filled without temporary vectors).
`main` is now commit `68e1efa`, which adds `for_each` variants of the
iteration benchmarks. The machine was quiet: bevy_ecs's numbers, the same
code in both builds, agree within a few percent.

### nalfecs's own benchmarks

| Benchmark | `main` | `container-lock` | Ratio (range) |
|---|---|---|---|
| lock a view per lookup, 1000 lookups | 136.1 µs | 58.9 µs | **0.43** (0.42–0.45) |
| one view, 1000 lookups (`container_get!`) | 7.13 µs | 35.83 µs | **5.16** (4.64–5.48) |
| `container_iter!` with a `for` loop, 100,000 | 42.9 µs | 83.0 µs | **1.93** (1.84–2.04) |
| `container_iter!` with `for_each`, 100,000 | 21.2 µs | 20.8 µs | 0.99 (0.94–1.05) |
| `container_iter!` with `for_each`, 1000 | 273 ns | 235 ns | 0.86 (0.82–0.88) |
| `component_iter_mut`, 100,000 | 12.6 µs | 12.5 µs | 1.02 |
| add 1000, then remove 1000 | 76.8 µs | 77.0 µs | 1.00 |
| one add and remove per scope | 324 ns | 345 ns | 1.07 |
| iterate C1 while 2 threads write C0 | 2.37 µs | 14.48 µs | **6.26** (5.67–6.94) |
| iterate C1 while 2 threads write C1 | 15.2 µs | 14.7 µs | 0.97 |
| iterate C1 while 2 threads add/remove, 1 per scope | 3.43 µs | 3.85 µs | 1.12 |
| iterate C1 while 2 threads add/remove, 100 per scope | 12.5 µs | 9.0 µs | 0.74 |
| iterate C1 alone | 1.68 µs | 1.48 µs | 0.89 |

### Against bevy_ecs

| Workload | nalfecs `main` | nalfecs `container-lock` | bevy_ecs |
|---|---|---|---|
| a view per lookup / `World::get`, 1000 lookups | 136.7 µs | 60.9 µs | 11.7 µs |
| one view / one query, 1000 lookups | 8.0 µs | 41.4 µs | 6.3 µs |
| iterate 3 components with a `for` loop, 100,000 | 34.5 µs | 87.0 µs | 102.2 µs |
| write 1 component, 100,000 | 6.3 µs | 6.2 µs | 62.5 µs |
| change 1000 of 100,000, find them | 30.7 µs | 59.3 µs | 47.5 µs |
| add 1000, then remove them | 71.2 µs | 71.0 µs | 53.6 µs |

### What changed

- **A view per lookup is now 2.3× faster than on `main`** (58.9 against
  136.1 µs), and 5× slower than bevy's `World::get` instead of 12×.
- **One view, many lookups is still 5× slower than `main`** (35.8 against
  7.1 µs; it was 11× before the fix). Without allocations, what is left is
  building the view's part for every lookup: finding the object type in
  the plan, and initialising and moving the part, which is now larger
  (8 inline slots). `main` builds its parts once, when the view is locked.
  Change detection, which looks up the 1000 objects it changes, is 2×
  slower for the same reason.
- **Iterating through `for_each` is as fast as on `main`, or faster**; a `for`
  loop over `container_iter!` is still 1.9× slower, because the parts are
  now built and moved per view.
- **Parallelism is lost where views of different components used to run at
  the same time** (6.3× slower), as before; elsewhere the branch is as fast
  or faster.

## Step 2: do the per-component locks matter?

Measured on 2026-12-15, `main` at commit `a0fad15` (views no longer
allocate for one object type) against the `container-lock` branch with all
its fixes. A probe locks a view for each of 1000 lookups, with 1, 2 and 3
components; it keeps the fastest of 1500 alternating trials, so load on the
machine only slows the trials it discards. Two rounds; the ranges below are
the two rounds' results.

| A view per lookup, ns per lookup | `main` | `container-lock` |
|---|---|---|
| read 1 component | 77–86 | 36–45 |
| read 2 components | 95–100 | 41–49 |
| read 3 components | 106–110 | 43–52 |
| write 1 component | 74–83 | 38–45 |
| write 2 components | 87–100 | 42–51 |
| write 3 components | 102–117 | 45–53 |
| one view, 1000 lookups (`<C0, mut C1>`) | 6–7 | 24–31 |

### Answer

**Yes: on `main`, each component lock costs about 15 ns**, the difference
between views of 1, 2 and 3 components. A typical view of 2 components
takes 3 locks (the object positions and each component), so about half of
its 90–100 ns is locking. On the branch, each component adds 3–4 ns, as the
whole view takes one lock.

**So the container-wide lock makes a view about 2× cheaper to lock**
(40–50 against 75–115 ns), **but lookups through a view it holds 4–5×
slower** (24–31 against 6–7 ns), because the branch builds the object type's
part for every lookup. It also makes writing views of different components
wait for each other.

Which is better depends on how a program uses views:

- **Many short views**, one or a few lookups each: the container-wide lock.
- **Long views** (iterating, or many lookups each), or **systems running in
  parallel** on different components: `main`'s per-component locks.

## `main` after steps 1 and 3

Measured on 2026-12-15: `main` at commit `d558e31` (views without
allocations, and `Container::with_world`) against commit `68e1efa` (before
both). nalfecs's own benchmarks in 6 rounds, the comparison with bevy_ecs
in 3, alternating. The benchmarks do not cover `with_world` yet.

| Benchmark | `68e1efa` | `d558e31` | Ratio (range) |
|---|---|---|---|
| lock a view per lookup, 1000 lookups | 139.9 µs | 106.7 µs | **0.77** (0.76–0.84) |
| one view, 1000 lookups | 7.24 µs | 8.65 µs | **1.20** (1.14–1.22) |
| `container_iter!`, 100,000, `for` / `for_each` | 43.7 / 21.2 µs | 43.3 / 21.4 µs | 0.99 / 1.01 |
| `container_iter!`, 1000, `for` / `for_each` | 505 / 272 ns | 461 / 249 ns | 0.91 / 0.91 |
| add 1000, then remove 1000 | 79.1 µs | 79.1 µs | 1.01 |
| contended benchmarks (7) | | | 0.94–1.06 |

In the comparison with bevy_ecs: a view per lookup 141.8 → 110.2 µs (0.79),
one view for 1000 lookups 8.1 → 9.3 µs (1.14). Iterating measured 11–15%
slower there, but so did bevy_ecs's own iteration (19–22%), whose code did
not change: an effect of how that binary was laid out, not of nalfecs. The
suite above shows iteration unchanged.

**Locking a view per lookup is 21–23% faster**, as the probe showed for
step 1. **Lookups through one view are 14–20% slower** (about 1.2 ns per
lookup), in both measurements: finding the object type's part now goes
through the inline list of parts, and every access to a part's positions
and guards distinguishes locked parts from the parts of a `World` view.

## Possible next steps

1. Done: `container_iter!` cannot make a `for` loop as fast as a loop per
   object type; its documentation now recommends `for_each`, which is.
2. Done: the branch builds a view's part without allocating.
3. Done on the branch: a lookup through a view went from 29 to 21 ns;
   what is left is building the part for every lookup, which an owned view
   cannot avoid in safe Rust.
4. Done on `main`: locking a view no longer allocates (117 to about 90 ns).
5. Done: the per-component locks cost about 15 ns each (step 2 above).
6. To get both, keep the per-component locks and add an exclusive,
   closure-based mode (`container.with_world(|world| ...)`): one lock,
   parts built once, so both locking and lookups are cheap, while ordinary
   views keep running in parallel.
