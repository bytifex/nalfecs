//! Benchmarks for nalfecs.
//!
//! Run all of them with `cargo bench`, or a subset with a filter, for example
//! `cargo bench -- contended`.
//!
//! - `single_thread`: the cost of each operation without any contention.
//! - `contended`: one thread's operation is timed while background threads
//!   run a competing workload on the same container. These show how well
//!   views and deferred scopes get along. They
//!   depend on the number of cores and on scheduling, so expect more noise.

use std::{
    hint::black_box,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use nalfecs::Container;

pub struct C0(pub u64);
pub struct C1(pub u64);
pub struct C2(pub u64);
pub struct C3(pub u64);

#[nalfecs::object(container_name = "BodyContainer")]
pub struct Body {
    c0: C0,
    c1: C1,
    c2: C2,
    c3: C3,
}

/// A second object type sharing some components, so views span two object
/// containers.
#[nalfecs::object(container_name = "MarkerContainer")]
pub struct Marker {
    c0: C0,
    c1: C1,
}

fn body(id: u64) -> Body {
    Body {
        c0: C0(id),
        c1: C1(id),
        c2: C2(id),
        c3: C3(id),
    }
}

fn new_container() -> Container {
    Container::new([
        Box::new(BodyContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
        Box::new(MarkerContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
    ])
}

/// `bodies` bodies with every 4th one removed again (so the storage has
/// holes, like after a while of play), plus a marker for every 4th body.
/// Returns the indices of the remaining bodies.
fn populated(bodies: u64) -> (Container, Vec<nalfecs::ObjectIndex>) {
    let container = new_container();
    let all: Vec<_> = container.deferred(|deferred| {
        (0..bodies)
            .map(|id| deferred.add(body(id)).unwrap())
            .collect()
    });

    let mut indices = Vec::new();
    container.deferred(|deferred| {
        for (id, index) in (0..bodies).zip(all) {
            if id % 4 == 3 {
                assert!(deferred.remove::<Body>(index));
                let _ = deferred
                    .add(Marker {
                        c0: C0(id),
                        c1: C1(id),
                    })
                    .unwrap();
            } else {
                indices.push(index);
            }
        }
    });

    (container, indices)
}

fn single_thread(c: &mut Criterion) {
    let mut group = c.benchmark_group("single_thread");

    for bodies in [1_000u64, 100_000] {
        let (container, indices) = populated(bodies);
        let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<C0, mut C1, mut C2>));

        group.throughput(Throughput::Elements(indices.len() as u64));
        group.bench_with_input(
            BenchmarkId::new("container_iter_3_components", bodies),
            &bodies,
            |b, _| {
                b.iter(|| {
                    let mut view = container.lock_view(&view_desc);
                    for (_index, c0, c1, c2) in
                        nalfecs::container_iter!(<C0, mut C1, mut C2>, &mut view)
                    {
                        c1.0 = c1.0.wrapping_add(c0.0);
                        c2.0 = c2.0.wrapping_add(1);
                    }
                })
            },
        );
        // The same through `for_each`, which runs each object type's objects
        // as one loop (see the Performance section of `container_iter!`).
        group.bench_with_input(
            BenchmarkId::new("container_iter_3_components_for_each", bodies),
            &bodies,
            |b, _| {
                b.iter(|| {
                    let mut view = container.lock_view(&view_desc);
                    nalfecs::container_iter!(<C0, mut C1, mut C2>, &mut view).for_each(
                        |(_index, c0, c1, c2)| {
                            c1.0 = c1.0.wrapping_add(c0.0);
                            c2.0 = c2.0.wrapping_add(1);
                        },
                    );
                })
            },
        );

        // Iterates the markers too, since they also have C1.
        group.throughput(Throughput::Elements(indices.len() as u64 + bodies / 4));
        group.bench_with_input(
            BenchmarkId::new("component_iter_mut", bodies),
            &bodies,
            |b, _| {
                b.iter(|| {
                    container.component_iter_mut::<C1, _>(|iter| {
                        iter.for_each(|c1| c1.0 = c1.0.wrapping_add(1))
                    })
                })
            },
        );
    }

    // After most objects were removed (for example the end of a wave), the
    // cost should follow the remaining objects, not the peak.
    {
        let container = new_container();
        let all: Vec<_> = container.deferred(|deferred| {
            (0..100_000)
                .map(|id| deferred.add(body(id)).unwrap())
                .collect()
        });
        container.deferred(|deferred| {
            for (id, index) in all.into_iter().enumerate() {
                if id % 10 != 0 {
                    assert!(deferred.remove::<Body>(index));
                }
            }
        });
        let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<C0, mut C1, mut C2>));

        group.throughput(Throughput::Elements(10_000));
        group.bench_function(
            "container_iter_3_components_after_removing_90_percent_of_100000",
            |b| {
                b.iter(|| {
                    let mut view = container.lock_view(&view_desc);
                    for (_index, c0, c1, c2) in
                        nalfecs::container_iter!(<C0, mut C1, mut C2>, &mut view)
                    {
                        c1.0 = c1.0.wrapping_add(c0.0);
                        c2.0 = c2.0.wrapping_add(1);
                    }
                })
            },
        );
    }

    let (container, indices) = populated(10_000);
    let lookups: Vec<_> = indices.iter().copied().step_by(7).take(1_000).collect();
    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<C0, mut C3>));

    group.throughput(Throughput::Elements(lookups.len() as u64));
    group.bench_function("container_get_one_view_for_all", |b| {
        b.iter(|| {
            let mut view = container.lock_view(&view_desc);
            for &index in &lookups {
                let (c0, c3) = nalfecs::container_get!(<C0, mut C3>, &mut view, index).unwrap();
                c3.0 = c3.0.wrapping_add(c0.0);
            }
        })
    });
    group.bench_function("container_get_view_per_lookup", |b| {
        b.iter(|| {
            for &index in &lookups {
                let mut view = container.lock_view_for_object(&view_desc, index);
                let (c0, c3) = nalfecs::container_get!(<C0, mut C3>, &mut view, index).unwrap();
                c3.0 = c3.0.wrapping_add(c0.0);
            }
        })
    });

    // A scope per change: the cost of one add and one remove, each applied
    // right away.
    group.throughput(Throughput::Elements(1));
    group.bench_function("add_remove_one_scope_each", |b| {
        let mut id = 0;
        b.iter(|| {
            let index = container.deferred(|deferred| deferred.add(body(id)).unwrap());
            container.deferred(|deferred| black_box(deferred.remove::<Body>(index)));
            id += 1;
        })
    });

    const BATCH: u64 = 1_000;
    group.throughput(Throughput::Elements(BATCH));
    group.bench_function("add_1000_in_one_scope_remove_1000_in_one_scope", |b| {
        b.iter(|| {
            let indices: Vec<_> = container.deferred(|deferred| {
                (0..BATCH)
                    .map(|id| deferred.add(body(id)).unwrap())
                    .collect()
            });
            container.deferred(|deferred| {
                for index in indices {
                    deferred.remove::<Body>(index);
                }
            });
        })
    });

    group.finish();
}

type Job = Box<dyn FnMut(&Container) + Send>;

/// A benchmark name and the background jobs to run while measuring.
type Scenario = (&'static str, fn() -> Vec<Job>);

/// Runs `jobs` in a loop on background threads while `measured` runs, and
/// returns what `measured` returns (the time it measured).
fn with_background(
    container: &Arc<Container>,
    jobs: Vec<Job>,
    measured: impl FnOnce() -> Duration,
) -> Duration {
    let stop = Arc::new(AtomicBool::new(false));
    let started = Arc::new(Barrier::new(jobs.len() + 1));

    let threads: Vec<_> = jobs
        .into_iter()
        .map(|mut job| {
            let (container, stop, started) = (container.clone(), stop.clone(), started.clone());
            thread::spawn(move || {
                started.wait();
                while !stop.load(Ordering::Relaxed) {
                    job(&container);
                }
            })
        })
        .collect();

    started.wait();
    let elapsed = measured();
    stop.store(true, Ordering::Relaxed);
    for thread in threads {
        thread.join().expect("background job panicked");
    }

    elapsed
}

fn write_c0() -> Job {
    Box::new(|container| {
        container
            .component_iter_mut::<C0, _>(|iter| iter.for_each(|c0| c0.0 = c0.0.wrapping_add(1)))
    })
}

fn write_c1() -> Job {
    Box::new(|container| {
        container
            .component_iter_mut::<C1, _>(|iter| iter.for_each(|c1| c1.0 = c1.0.wrapping_add(1)))
    })
}

/// One scope adding a body, then one scope removing it.
fn add_remove_one_scope_each() -> Job {
    let mut id = 0;
    Box::new(move |container| {
        let index = container.deferred(|deferred| deferred.add(body(id)).unwrap());
        container.deferred(|deferred| black_box(deferred.remove::<Body>(index)));
        id += 1;
    })
}

/// One scope adding 100 bodies, then one scope removing them, like a system
/// doing a bounded number of changes per frame.
fn add_remove_100_per_scope() -> Job {
    let mut id = 0;
    Box::new(move |container| {
        let indices: Vec<_> = container.deferred(|deferred| {
            (0..100)
                .map(|offset| deferred.add(body(id + offset)).unwrap())
                .collect()
        });
        container.deferred(|deferred| {
            for index in indices {
                deferred.remove::<Body>(index);
            }
        });
        id += 100;
    })
}

fn contended(c: &mut Criterion) {
    let mut group = c.benchmark_group("contended");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(5));

    const BODIES: u64 = 10_000;

    let iterate_c1 = |container: &Container, iters: u64| {
        let start = Instant::now();
        for _ in 0..iters {
            container.component_iter_mut::<C1, _>(|iter| {
                iter.for_each(|c1| c1.0 = c1.0.wrapping_add(1))
            });
        }
        start.elapsed()
    };

    let iteration_scenarios: [Scenario; 5] = [
        ("iterate_c1_alone", Vec::new),
        ("iterate_c1_while_2_threads_write_c0", || {
            vec![write_c0(), write_c0()]
        }),
        ("iterate_c1_while_2_threads_write_c1", || {
            vec![write_c1(), write_c1()]
        }),
        (
            "iterate_c1_while_2_threads_add_remove_one_scope_each",
            || vec![add_remove_one_scope_each(), add_remove_one_scope_each()],
        ),
        (
            "iterate_c1_while_2_threads_add_remove_100_per_scope",
            || vec![add_remove_100_per_scope(), add_remove_100_per_scope()],
        ),
    ];

    for (name, jobs) in iteration_scenarios {
        group.bench_function(name, |b| {
            b.iter_custom(|iters| {
                let container = Arc::new(populated(BODIES).0);
                with_background(&container, jobs(), || iterate_c1(&container, iters))
            })
        });
    }

    group.bench_function("add_remove_one_scope_each_while_2_threads_iterate", |b| {
        b.iter_custom(|iters| {
            let container = Arc::new(populated(BODIES).0);
            with_background(&container, vec![write_c0(), write_c1()], || {
                let start = Instant::now();
                for id in 0..iters {
                    let index = container.deferred(|deferred| deferred.add(body(id)).unwrap());
                    container.deferred(|deferred| black_box(deferred.remove::<Body>(index)));
                }
                start.elapsed()
            })
        })
    });

    // Queuing in one scope; applying everything at its end is included,
    // amortized over `iters`.
    group.bench_function(
        "queue_add_remove_in_one_scope_while_2_threads_iterate",
        |b| {
            b.iter_custom(|iters| {
                let container = Arc::new(populated(BODIES).0);
                with_background(&container, vec![write_c0(), write_c1()], || {
                    let start = Instant::now();
                    container.deferred(|deferred| {
                        for id in 0..iters {
                            let index = deferred.add(body(id)).unwrap();
                            deferred.remove::<Body>(index);
                        }
                    });
                    start.elapsed()
                })
            })
        },
    );

    group.finish();
}

criterion_group!(benches, single_thread, contended);
criterion_main!(benches);
