# Benchmark results: `#[inline]` on the per-call paths

Measured on 2026-12-14, on the development machine (Windows 11, release
builds, the benchmarks in `nalfecs/benches/nalfecs.rs`).

## Question

A build with link-time optimisation (LTO) was 9–20% faster than a normal
build on lookups, view locks and adds/removes. Without LTO, the calling crate
cannot inline nalfecs's non-generic functions, so commit `c38bca5` marked the
small ones on those paths `#[inline]`. Does that recover the LTO gain in a
normal build?

## Method

Three builds of the same code:

| Build | What it is |
|---|---|
| without | commit `a553042`: before `#[inline]`, normal release build |
| `#[inline]` | commit `c38bca5`: with the attributes, normal release build |
| LTO | commit `a553042` with `lto = "fat"` and `codegen-units = 1` |

Each benchmark ran 6 rounds; every round runs all three builds, in an order
that rotates from round to round, so each build runs first, second and third
twice. Ratios compare two builds within the same round, which cancels most of
the machine's drift during the run. The computer was idle.

## Results

Medians of 6 rounds. The ratio column is the median of the per-round ratios,
with their range.

| Benchmark | without | `#[inline]` | `#[inline]` / without | LTO | LTO / without |
|---|---|---|---|---|---|
| one view, 1000 lookups (`container_get!`) | 7.10 µs | 7.23 µs | 1.02 (0.87–1.09) | 5.65 µs | **0.79** |
| lock a view per lookup, 1000 lookups | 135.8 µs | 133.1 µs | 1.00 (0.94–1.07) | 111.5 µs | **0.85** |
| add 1000, then remove 1000, one scope each | 77.5 µs | 77.7 µs | 1.01 (0.91–1.04) | 70.0 µs | **0.92** |
| one add and one remove per scope | 324 ns | 330 ns | 1.00 (0.95–1.09) | 291 ns | **0.90** |
| `container_iter!`, 3 components, 1000 objects | 478 ns | 477 ns | 1.01 (0.95–1.07) | 468 ns | 0.98 |
| `container_iter!`, 3 components, 100,000 objects | 42.8 µs | 44.0 µs | 1.06 (0.99–1.24) | 45.0 µs | 1.08 |
| `container_iter!` after removing 90% of 100,000 | 5.83 µs | 5.91 µs | 1.01 (0.98–1.07) | 5.86 µs | 1.00 |
| `component_iter_mut`, 1000 | 513 ns | 582 ns | 1.05 (0.95–1.37) | 615 ns | 1.18 (noisy) |
| `component_iter_mut`, 100,000 | 12.2 µs | 12.6 µs | 1.08 (0.95–1.19) | 12.1 µs | 1.00 |
| contended benchmarks (7) | | | 0.96–1.05 | | 0.90–0.99 |

## Conclusions

- **`#[inline]` made no measurable difference.** Every ratio is within noise
  of 1.00. The attributes are harmless, but they do not recover the LTO gain.
- **LTO is still clearly faster** where it was before: lookups 21% (one view)
  and 15% (a view per lookup), adds and removes 8–10%. Iteration is
  unchanged, as expected: that code is generic and compiled in the calling
  crate either way.
- **So the gain comes from something other than cross-crate inlining of the
  marked functions.** Candidates:
  - `codegen-units = 1`, which lets the compiler inline within nalfecs
    itself, across its own code units (for example inside `Deferred::end`
    or `Container::lock_view`'s helpers);
  - LTO devirtualising the `dyn ObjectContainer` calls (applying pending
    operations, locking components), which a normal build cannot.

## Possible next steps

- Build with only `codegen-units = 1`, and with only `lto = "fat"`, to see
  which of the two gives the gain.
- Applications can get the gain today by setting `lto = "fat"` (or `"thin"`)
  and `codegen-units = 1` in their own release profile, which is common for
  games; the README could recommend it.
