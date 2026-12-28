//! Micro benchmarks: `cargo bench -p nalfecs`.
//!
//! An argument selects the benchmarks whose name contains it, e.g.
//! `cargo bench -p nalfecs -- lookups`.
//!
//! Every benchmark runs `RUNS` times, and the median is printed: per operation, and in total.

use std::{
    hint::black_box,
    sync::Barrier,
    time::{Duration, Instant},
};

use nalfecs::{Container, ObjectIndex, TaskGuard, component_types, components};

pub struct C0(pub u64);
pub struct C1(pub u64);
pub struct C2(pub u64);

#[nalfecs::object]
pub struct Body {
    c0: C0,
    c1: C1,
    c2: C2,
}

/// A second object type with the components of a body.
#[nalfecs::object]
pub struct Marker {
    c2: C2,
    c1: C1,
    c0: C0,
}

pub struct C3(pub u64);
pub struct C4(pub u64);
pub struct C5(pub u64);
pub struct C6(pub u64);
pub struct C7(pub u64);

/// An object type with enough components for long component lists.
#[nalfecs::object]
pub struct Wide {
    c0: C0,
    c1: C1,
    c2: C2,
    c3: C3,
    c4: C4,
    c5: C5,
    c6: C6,
    c7: C7,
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
    let mut guard = TaskGuard::new();
    let container = new_container();
    let indices = (0..OBJECTS)
        .map(|id| {
            container
                .add_blocking(&mut guard, body(id))
                .expect("bodies are stored")
                .into()
        })
        .collect();

    (container, indices)
}

/// A container with `OBJECTS` objects, half of them bodies and half of them markers.
fn bodies_and_markers() -> Container {
    let mut guard = TaskGuard::new();
    let container = new_container();
    for id in 0..OBJECTS / 2 {
        container
            .add_blocking(&mut guard, body(id))
            .expect("bodies are stored");
        container
            .add_blocking(&mut guard, marker(id))
            .expect("markers are stored");
    }

    container
}

/// A container with `OBJECTS` wide objects.
fn wides() -> Container {
    let mut guard = TaskGuard::new();
    let container = Container::builder().with_container_of::<Wide>().build();
    for id in 0..OBJECTS as u64 {
        let wide = Wide {
            c0: C0(id),
            c1: C1(id),
            c2: C2(id),
            c3: C3(id),
            c4: C4(id),
            c5: C5(id),
            c6: C6(id),
            c7: C7(id),
        };
        container
            .add_blocking(&mut guard, wide)
            .expect("wide objects are stored");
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
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(C0, C1, C2));

    benchmarks.bench(
        &format!("iterate 3 components, {objects}: object_type.iter()"),
        OBJECTS,
        || {
            timed(|| {
                let mut sum = 0;
                for object_type in container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .object_types()
                {
                    for (_index, components!(c0, c1, c2)) in object_type.iter() {
                        sum += c0.0 + c1.0 + c2.0;
                    }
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
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .for_each(|_index, components!(c0, c1, c2)| sum += c0.0 + c1.0 + c2.0);
                black_box(sum);
            })
        },
    );

    benchmarks.bench(
        &format!("iterate 3 components, {objects}: view.fold()"),
        OBJECTS,
        || {
            timed(|| {
                let sum = container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .fold(0, |sum, _index, components!(c0, c1, c2)| {
                        sum + c0.0 + c1.0 + c2.0
                    });
                black_box(sum);
            })
        },
    );

    benchmarks.bench(
        &format!("iterate 3 components, {objects}: view.sum()"),
        OBJECTS,
        || {
            timed(|| {
                let sum: u64 = container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .sum(|_index, components!(c0, c1, c2)| c0.0 + c1.0 + c2.0);
                black_box(sum);
            })
        },
    );

    // The searches look for an object that isn't there, so they visit every object.
    benchmarks.bench(
        &format!("search 3 components, {objects}: view.count()"),
        OBJECTS,
        || {
            timed(|| {
                let count = container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .count(|_index, components!(c0, c1, c2)| c0.0 + c1.0 + c2.0 == u64::MAX);
                black_box(count);
            })
        },
    );

    benchmarks.bench(
        &format!("search 3 components, {objects}: view.any()"),
        OBJECTS,
        || {
            timed(|| {
                let any = container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .any(|_index, components!(c0, c1, c2)| c0.0 + c1.0 + c2.0 == u64::MAX);
                black_box(any);
            })
        },
    );

    benchmarks.bench(
        &format!("search 3 components, {objects}: view.all()"),
        OBJECTS,
        || {
            timed(|| {
                let all = container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .all(|_index, components!(c0, c1, c2)| c0.0 + c1.0 + c2.0 != u64::MAX);
                black_box(all);
            })
        },
    );

    benchmarks.bench(
        &format!("search 3 components, {objects}: view.find()"),
        OBJECTS,
        || {
            timed(|| {
                let session = container.enter_blocking(&mut guard, &descriptor);
                let view = session.views();
                let found =
                    view.find(|_index, components!(c0, c1, c2)| c0.0 + c1.0 + c2.0 == u64::MAX);
                black_box(found.is_some());
            })
        },
    );
}

/// Like `iterate`, but the loop also uses each object's index.
fn iterate_with_index(benchmarks: &Benchmarks, container: &Container) {
    let mut guard = TaskGuard::new();
    let descriptor = container.view_descriptor(component_types!(C0, C1, C2));

    benchmarks.bench(
        "iterate 3 components and the index: view.for_each()",
        OBJECTS,
        || {
            timed(|| {
                let mut sum = 0;
                container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .for_each(|index, components!(c0, c1, c2)| {
                        black_box(index);
                        sum += c0.0 + c1.0 + c2.0;
                    });
                black_box(sum);
            })
        },
    );

    benchmarks.bench(
        "iterate 3 components and the index: object_type.iter()",
        OBJECTS,
        || {
            timed(|| {
                let mut sum = 0;
                for object_type in container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .object_types()
                {
                    for (index, components!(c0, c1, c2)) in object_type.iter() {
                        black_box(index);
                        sum += c0.0 + c1.0 + c2.0;
                    }
                }
                black_box(sum);
            })
        },
    );
}

/// Iterates over a list of components of the wide objects in `$container`.
///
/// Each list is iterated by several loops. With a single loop the compiler inlines the
/// iterator whatever it costs, which hides an iterator that is too costly to inline.
macro_rules! iterate_wide {
    ($benchmarks:expr, $container:expr, $guard:expr, $count:literal, $($component:ident: $type:ident),+) => {{
        let descriptor = $container.view_descriptor(component_types!($($type),+));

        $benchmarks.bench(
            concat!("iterate ", $count, " components and the index: view.for_each()"),
            OBJECTS,
            || {
                timed(|| {
                    let mut sum = 0;
                    $container
                        .enter_blocking($guard, &descriptor)
                        .views()
                        .for_each(|index, components!($($component),+)| {
                            black_box(index);
                            $(sum += $component.0;)+
                        });
                    black_box(sum);
                })
            },
        );

        $benchmarks.bench(
            concat!("iterate ", $count, " components: view.for_each()"),
            OBJECTS,
            || {
                timed(|| {
                    let mut sum = 0;
                    $container
                        .enter_blocking($guard, &descriptor)
                        .views()
                        .for_each(|_index, components!($($component),+)| {
                            $(sum += $component.0;)+
                        });
                    black_box(sum);
                })
            },
        );

        $benchmarks.bench(
            concat!("iterate ", $count, " components: object_type.iter()"),
            OBJECTS,
            || {
                timed(|| {
                    let mut sum = 0;
                    let session = $container.enter_blocking($guard, &descriptor);
                    for object_type in session.views().object_types() {
                        for (_index, components!($($component),+)) in object_type.iter() {
                            $(sum += $component.0;)+
                        }
                    }
                    black_box(sum);
                })
            },
        );
    }};
}

fn iterate_long_lists(benchmarks: &Benchmarks) {
    let mut guard = TaskGuard::new();
    let container = wides();

    iterate_wide!(benchmarks, container, &mut guard, 4, c0: C0, c1: C1, c2: C2, c3: C3);
    iterate_wide!(
        benchmarks, container, &mut guard, 8, c0: C0, c1: C1, c2: C2, c3: C3, c4: C4, c5: C5, c6: C6,
        c7: C7
    );
}

fn look_up(benchmarks: &Benchmarks) {
    let mut guard = TaskGuard::new();
    let (container, indices) = bodies();
    let lookups = lookups(&indices);
    let descriptor = container.view_descriptor(component_types!(C0, C1));

    benchmarks.bench(
        "lookups of 2 components: one view, view.get()",
        LOOKUPS,
        || {
            timed(|| {
                let session = container.enter_blocking(&mut guard, &descriptor);
                let view = session.views();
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
                    if let Some(components!(c0, c1)) = container
                        .enter_blocking(&mut guard, &descriptor)
                        .views()
                        .get(*index)
                    {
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
                black_box(
                    container
                        .enter_blocking(&mut guard, &descriptor)
                        .views()
                        .len(),
                );
            }
        })
    });
}

fn write(benchmarks: &Benchmarks) {
    let mut guard = TaskGuard::new();
    let (container, _indices) = bodies();
    let descriptor = container.view_descriptor(component_types!(C1));

    benchmarks.bench(
        "write 1 component: bulk_update_later + apply",
        OBJECTS,
        || {
            timed(|| {
                container.bulk_update_later(&guard, &descriptor, |_index, components!(mut c1)| {
                    c1.0 += 1
                });
                container.apply_pending_blocking(&mut guard);
            })
        },
    );

    benchmarks.bench(
        "write 1 component: update_later per object + apply",
        OBJECTS,
        || {
            timed(|| {
                container
                    .enter_blocking(&mut guard, &descriptor)
                    .views()
                    .for_each(|_index, components!(c1)| {
                        c1.update_later(|c1| c1.0 += 1);
                    });
                container.apply_pending_blocking(&mut guard);
            })
        },
    );
}

fn add_and_remove(benchmarks: &Benchmarks) {
    let mut guard = TaskGuard::new();
    benchmarks.bench("add: add", OBJECTS, || {
        let container = new_container();
        timed(|| {
            for id in 0..OBJECTS {
                black_box(container.add_blocking(&mut guard, body(id)).is_ok());
            }
        })
    });

    benchmarks.bench("add: add_later + apply", OBJECTS, || {
        let container = new_container();
        timed(|| {
            for id in 0..OBJECTS {
                black_box(container.add_later(&guard, body(id)).is_ok());
            }
            container.apply_pending_blocking(&mut guard);
        })
    });

    benchmarks.bench("remove: remove_later + apply", OBJECTS, || {
        let (container, indices) = bodies();
        timed(|| {
            for index in &indices {
                container.remove_later(&guard, *index);
            }
            container.apply_pending_blocking(&mut guard);
        })
    });
}

/// Threads that queue removals at the same time. The time is that of all threads together.
fn queue_from_threads(benchmarks: &Benchmarks) {
    let mut guard = TaskGuard::new();
    const THREADS: usize = 4;

    let (container, indices) = bodies();
    let descriptor = container.view_descriptor(component_types!(C0));
    // The removal of an object that is gone costs its queueing, and little when it is applied.
    for index in &indices {
        container.remove_later(&guard, *index);
    }
    container.apply_pending_blocking(&mut guard);

    for (in_a_session, name) in [
        (false, "queue: remove_later, 4 threads at once"),
        (
            true,
            "queue: remove_later, 4 threads at once, each in a session",
        ),
    ] {
        benchmarks.bench(name, OBJECTS, || {
            let barrier = Barrier::new(THREADS);
            let queueing = {
                // Held so that no thread applies the queue within its time when its session
                // ends.
                let _session = container.enter_blocking(&mut guard, &descriptor);
                std::thread::scope(|scope| {
                    let threads: Vec<_> = indices
                        .chunks(OBJECTS / THREADS)
                        .map(|indices| {
                            let (container, descriptor, barrier) =
                                (&container, &descriptor, &barrier);
                            scope.spawn(move || {
                                let mut guard = TaskGuard::new();
                                barrier.wait();
                                timed(|| {
                                    if in_a_session {
                                        let session =
                                            container.enter_blocking(&mut guard, descriptor);
                                        for index in indices {
                                            session.remove_later(*index);
                                        }
                                    } else {
                                        for index in indices {
                                            container.remove_later(&guard, *index);
                                        }
                                    }
                                })
                            })
                        })
                        .collect();

                    threads
                        .into_iter()
                        .map(|thread| thread.join().expect("a queueing thread panicked"))
                        .sum::<Duration>()
                })
            };
            container.apply_pending_blocking(&mut guard);

            queueing
        });
    }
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
    iterate_with_index(&benchmarks, &bodies);
    iterate_long_lists(&benchmarks);
    look_up(&benchmarks);
    write(&benchmarks);
    add_and_remove(&benchmarks);
    queue_from_threads(&benchmarks);
}
