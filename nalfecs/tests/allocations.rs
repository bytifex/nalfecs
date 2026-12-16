//! The paths documented to allocate nothing, checked with a counting
//! allocator. The count is per thread, so tests running in parallel do not
//! disturb each other.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};

use nalfecs::Container;

struct Counting;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: forwards to the system allocator, only counting the calls.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
        // SAFETY: the caller's guarantees are passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's guarantees are passed on.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// How many allocations `f` makes on this thread.
fn allocations(f: impl FnOnce()) -> usize {
    let before = ALLOCATIONS.with(Cell::get);
    f();
    ALLOCATIONS.with(Cell::get) - before
}

pub struct A(pub u32);
pub struct B(pub u32);
pub struct C(pub u32);
pub struct D(pub u32);

#[nalfecs::object]
pub struct Thing {
    a: A,
    b: B,
    c: C,
    d: D,
}

#[nalfecs::object]
pub struct Other {
    a: A,
}

fn container() -> Container {
    let container = Container::builder().with::<Thing>().build();
    for i in 0..10 {
        let _ = container.add_later(Thing {
            a: A(i),
            b: B(i),
            c: C(i),
            d: D(i),
        });
    }
    // Applied now, not by the first access that is measured.
    container.apply_pending();
    container
}

#[test]
fn locking_a_view_of_one_object_type_with_up_to_4_components() {
    let container = container();
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<A, B, C, D>));
    let writing = container.view_descriptor(nalfecs::type_descriptors!(<mut A, B, C, D>));
    let thing = container
        .add_later(Thing {
            a: A(0),
            b: B(0),
            c: C(0),
            d: D(0),
        })
        .unwrap();
    container.apply_pending();
    assert_eq!(
        allocations(|| {
            let mut view = container.lock_view(&reading);
            let sum: u32 = nalfecs::container_iter!(<A, B, C, D>, &mut view)
                .map(|(_, a, b, c, d)| a.0 + b.0 + c.0 + d.0)
                .sum();
            assert!(sum > 0);
            let _ = nalfecs::container_get!(<A, B, C, D>, &mut view, thing);
            drop(view);
            drop(container.lock_view_for_object(&reading, thing));
            container.write(&writing, |view| {
                nalfecs::container_iter!(<mut A, B, C, D>, view)
                    .for_each(|(_, a, b, c, d)| a.0 += b.0 + c.0 + d.0);
                let _ = nalfecs::container_get!(<mut A, B, C, D>, view, thing);
            });
        }),
        0
    );
}

/// Each `set_later` costs a push into the view's buffer; committing it
/// allocates the box of the batch, and the buffer's growth.
#[test]
fn writing_later_allocates_per_batch_not_per_write() {
    let container = container();
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<A>));
    container.apply_pending();
    let counted = |writes: u32| {
        allocations(|| {
            let mut view = container.lock_view(&reading);
            for (_, a) in nalfecs::container_iter!(<A>, &mut view).take(writes as usize) {
                let amount = writes;
                a.update_later(move |a| a.0 += amount);
            }
        })
    };
    let few = counted(2);
    let many = counted(10);
    assert!(
        many <= few + 4,
        "allocations grow with the buffers, not with every write: {few} for 2, {many} for 10"
    );
}

#[test]
fn component_iter_of_one_object_type() {
    let container = container();
    assert_eq!(
        allocations(|| {
            let sum: u32 = container.component_iter::<A, _>(|a| a.map(|a| a.0).sum());
            assert_eq!(sum, 45);
        }),
        0
    );
}

#[test]
fn component_and_component_mut() {
    let container = container();
    let thing = container
        .add_later(Thing {
            a: A(1),
            b: B(0),
            c: C(0),
            d: D(0),
        })
        .unwrap();
    container.apply_pending();
    assert_eq!(
        allocations(|| {
            container.component_mut::<A, _>(thing, |a| a.0 += 1);
            assert_eq!(container.component::<A, _>(thing, |a| a.0), Some(2));
        }),
        0
    );
}

/// Several object types: views keep one part inline, so the parts allocate.
/// Documented, and checked here so the documentation stays right.
#[test]
fn several_object_types_allocate() {
    let container = Container::builder().with::<Thing>().with::<Other>().build();
    let _ = container.add_later(Other { a: A(1) });
    assert_ne!(
        allocations(|| {
            container.component_iter::<A, _>(|a| a.count());
        }),
        0
    );
}

/// Writing later reuses its buffers: once they have grown to fit, a frame
/// that queues writes, removals and adds, and applies them, allocates
/// nothing.
#[test]
fn a_steady_frame_of_queued_writes_allocates_nothing() {
    let container = container();
    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<A, B>));
    let frame = |id: u32| {
        let mut view = container.lock_view(&view_desc);
        let mut removed = 0;
        for (thing, a, b) in nalfecs::container_iter!(<A, B>, &mut view) {
            a.set_later(A(a.0 + 1));
            let step = b.0 % 3;
            b.update_later(move |b| b.0 += step);
            if (a.0 + id).is_multiple_of(4) {
                thing.remove_later();
                removed += 1;
            }
        }
        drop(view);
        for _ in 0..removed {
            container
                .add_later(Thing {
                    a: A(id),
                    b: B(1),
                    c: C(0),
                    d: D(0),
                })
                .unwrap();
        }
        container.apply_pending();
    };
    for id in 0..20 {
        frame(id);
    }
    assert_eq!(allocations(|| frame(20)), 0);
}

/// A bulk update costs one allocation, whatever the number of objects.
#[test]
fn a_bulk_update_allocates_once() {
    let container = container();
    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut A, B>));
    let update = || {
        container.update_all_later(&view_desc, |(_thing, mut a, b)| a.change().0 += b.0);
        container.apply_pending();
    };
    update();
    assert_eq!(allocations(update), 1);
}
