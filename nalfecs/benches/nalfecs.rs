//! Micro benchmarks of the old and the new API on the same workloads: `cargo bench -p nalfecs`.
//!
//! An argument selects the benchmarks whose name contains it, e.g.
//! `cargo bench -p nalfecs -- lookups`.
//!
//! Every benchmark runs `RUNS` times, and the median is printed: per operation, and in total.

use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use nalfecs::{ComponentAccess, Container, ObjectIndex, component_types, components};

pub struct C0(pub u64);
pub struct C1(pub u64);
pub struct C2(pub u64);

#[nalfecs::object(container_name = "BodyContainer")]
pub struct Body {
    c0: C0,
    c1: C1,
    c2: C2,
}

/// A second object type with the components of a body.
#[nalfecs::object(container_name = "MarkerContainer")]
pub struct Marker {
    c2: C2,
    c1: C1,
    c0: C0,
}

const OBJECTS: usize = 100_000;
const LOOKUPS: usize = 1_000;
const RUNS: usize = 31;

fn body(id: usize) -> Body {
    Body {
        c0: C0(id as u64),
        c1: C1(id as u64),
        c2: C2(id as u64),
    }
}

fn marker(id: usize) -> Marker {
    Marker {
        c2: C2(id as u64),
        c1: C1(id as u64),
        c0: C0(id as u64),
    }
}

fn new_container() -> Container {
    Container::builder()
        .with_container_of::<Body>()
        .with_container_of::<Marker>()
        .build()
}

/// A container with `OBJECTS` bodies, and their indices.
fn bodies() -> (Container, Vec<ObjectIndex>) {
    let container = new_container();
    let indices = (0..OBJECTS)
        .map(|id| container.try_add(body(id)).expect("bodies are stored"))
        .collect();

    (container, indices)
}

/// A container with `OBJECTS` objects, half of them bodies and half of them markers.
fn bodies_and_markers() -> Container {
    let container = new_container();
    for id in 0..OBJECTS / 2 {
        container.try_add(body(id)).expect("bodies are stored");
        container.try_add(marker(id)).expect("markers are stored");
    }

    container
}

/// `LOOKUPS` of `indices`, spread over all of them.
fn lookups(indices: &[ObjectIndex]) -> Vec<ObjectIndex> {
    (0..LOOKUPS)
        .map(|lookup| indices[(lookup * 7919) % indices.len()])
        .collect()
}

struct Benchmarks {
    filter: Option<String>,
}

impl Benchmarks {
    /// Calls `run` `RUNS` times, and prints the median of the times it returns, for
    /// `operations` operations.
    fn bench(&self, name: &str, operations: usize, mut run: impl FnMut() -> Duration) {
        if let Some(filter) = &self.filter
            && !name.contains(filter.as_str())
        {
            return;
        }

        let mut times: Vec<Duration> = (0..RUNS).map(|_| run()).collect();
        times.sort();
        let median = times[RUNS / 2];
        println!(
            "{name:<58} {:>9.2} ns/op {:>10.1} µs",
            median.as_nanos() as f64 / operations as f64,
            median.as_secs_f64() * 1_000_000.0
        );
    }
}

fn timed(f: impl FnOnce()) -> Duration {
    let start = Instant::now();
    f();
    start.elapsed()
}

fn iterate(benchmarks: &Benchmarks, objects: &str, container: &Container) {
    let old_descriptor = container.view_descriptor(&[
        ComponentAccess::immutable::<C0>(),
        ComponentAccess::immutable::<C1>(),
        ComponentAccess::immutable::<C2>(),
    ]);
    let descriptor = container.view_descriptor(component_types!(C0, C1, C2));

    benchmarks.bench(
        &format!("iterate 3 components, {objects}: old container_iter!"),
        OBJECTS,
        || {
            timed(|| {
                let mut sum = 0;
                for (_index, c0, c1, c2) in
                    nalfecs::container_iter!(<C0, C1, C2>, container, &old_descriptor)
                {
                    sum += c0.0 + c1.0 + c2.0;
                }
                black_box(sum);
            })
        },
    );

    benchmarks.bench(
        &format!("iterate 3 components, {objects}: view.iter()"),
        OBJECTS,
        || {
            timed(|| {
                let mut sum = 0;
                for (_index, components!(c0, c1, c2)) in container.view(&descriptor).iter() {
                    sum += c0.0 + c1.0 + c2.0;
                }
                black_box(sum);
            })
        },
    );

    benchmarks.bench(
        &format!("iterate 3 components, {objects}: view.for_each()"),
        OBJECTS,
        || {
            timed(|| {
                let mut sum = 0;
                container
                    .view(&descriptor)
                    .for_each(|_index, components!(c0, c1, c2)| sum += c0.0 + c1.0 + c2.0);
                black_box(sum);
            })
        },
    );
}

fn look_up(benchmarks: &Benchmarks) {
    let (container, indices) = bodies();
    let lookups = lookups(&indices);
    let old_descriptor = container.view_descriptor(&[
        ComponentAccess::immutable::<C0>(),
        ComponentAccess::immutable::<C1>(),
    ]);
    let descriptor = container.view_descriptor(component_types!(C0, C1));

    benchmarks.bench(
        "lookups of 2 components: old container_get!",
        LOOKUPS,
        || {
            timed(|| {
                let mut sum = 0;
                for index in &lookups {
                    if let Some((c0, c1)) =
                        nalfecs::container_get!(<C0, C1>, container, &old_descriptor, *index)
                    {
                        sum += c0.0 + c1.0;
                    }
                }
                black_box(sum);
            })
        },
    );

    benchmarks.bench(
        "lookups of 2 components: one view, view.get()",
        LOOKUPS,
        || {
            timed(|| {
                let view = container.view(&descriptor);
                let mut sum = 0;
                for index in &lookups {
                    if let Some(components!(c0, c1)) = view.get(*index) {
                        sum += c0.0 + c1.0;
                    }
                }
                black_box(sum);
            })
        },
    );

    benchmarks.bench(
        "lookups of 2 components: a view per lookup",
        LOOKUPS,
        || {
            timed(|| {
                let mut sum = 0;
                for index in &lookups {
                    if let Some(components!(c0, c1)) = container.view(&descriptor).get(*index) {
                        sum += c0.0 + c1.0;
                    }
                }
                black_box(sum);
            })
        },
    );

    benchmarks.bench("take and drop a view of 2 components", LOOKUPS, || {
        timed(|| {
            for _ in 0..LOOKUPS {
                black_box(container.view(&descriptor).len());
            }
        })
    });
}

fn write(benchmarks: &Benchmarks) {
    let (container, _indices) = bodies();
    let old_descriptor = container.view_descriptor(&[ComponentAccess::mutable::<C1>()]);
    let descriptor = container.view_descriptor(component_types!(C1));

    benchmarks.bench(
        "write 1 component: old container_iter!, in place",
        OBJECTS,
        || {
            timed(|| {
                for (_index, c1) in nalfecs::container_iter!(<mut C1>, container, &old_descriptor) {
                    c1.0 += 1;
                }
            })
        },
    );

    benchmarks.bench(
        "write 1 component: bulk_update_later + apply",
        OBJECTS,
        || {
            timed(|| {
                container.bulk_update_later(&descriptor, |_index, components!(mut c1)| c1.0 += 1);
                container.apply_pending();
            })
        },
    );

    benchmarks.bench(
        "write 1 component: update_later per object + apply",
        OBJECTS,
        || {
            timed(|| {
                for (_index, components!(c1)) in container.view(&descriptor).iter() {
                    c1.update_later(|c1| c1.0 += 1);
                }
                container.apply_pending();
            })
        },
    );
}

fn add_and_remove(benchmarks: &Benchmarks) {
    benchmarks.bench("add: old add", OBJECTS, || {
        let container = new_container();
        timed(|| {
            for id in 0..OBJECTS {
                black_box(container.add(body(id)));
            }
        })
    });

    benchmarks.bench("add: try_add", OBJECTS, || {
        let container = new_container();
        timed(|| {
            for id in 0..OBJECTS {
                black_box(container.try_add(body(id)).is_ok());
            }
        })
    });

    benchmarks.bench("add: try_add_later + apply", OBJECTS, || {
        let container = new_container();
        timed(|| {
            for id in 0..OBJECTS {
                black_box(container.try_add_later(body(id)).is_ok());
            }
            container.apply_pending();
        })
    });

    benchmarks.bench("remove: old remove", OBJECTS, || {
        let (container, indices) = bodies();
        timed(|| {
            for index in &indices {
                black_box(container.remove::<Body>(*index).is_some());
            }
        })
    });

    benchmarks.bench("remove: remove_later + apply", OBJECTS, || {
        let (container, indices) = bodies();
        timed(|| {
            for index in &indices {
                container.remove_later(*index);
            }
            container.apply_pending();
        })
    });
}

fn main() {
    let benchmarks = Benchmarks {
        filter: std::env::args()
            .skip(1)
            .find(|argument| !argument.starts_with('-')),
    };

    let (bodies, _indices) = bodies();
    iterate(&benchmarks, "1 object type", &bodies);
    iterate(&benchmarks, "2 object types", &bodies_and_markers());
    look_up(&benchmarks);
    write(&benchmarks);
    add_and_remove(&benchmarks);
}
