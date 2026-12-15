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
    container.deferred(|deferred| {
        for i in 0..10 {
            let _ = deferred.add(Thing {
                a: A(i),
                b: B(i),
                c: C(i),
                d: D(i),
            });
        }
    });
    container
}

#[test]
fn locking_a_view_of_one_object_type_with_up_to_4_components() {
    let container = container();
    let desc = container.view_descriptor(nalfecs::type_descriptors!(<mut A, B, C, D>));
    let thing = container.deferred(|deferred| {
        deferred
            .add(Thing {
                a: A(0),
                b: B(0),
                c: C(0),
                d: D(0),
            })
            .unwrap()
    });
    assert_eq!(
        allocations(|| {
            let mut view = container.lock_view(&desc);
            nalfecs::container_iter!(<mut A, B, C, D>, &mut view)
                .for_each(|(_, a, b, c, d)| a.0 += b.0 + c.0 + d.0);
            let _ = nalfecs::container_get!(<mut A, B, C, D>, &mut view, thing);
            drop(view);
            drop(container.lock_view_for_object(&desc, thing));
        }),
        0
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
    let thing = container.deferred(|deferred| {
        deferred
            .add(Thing {
                a: A(1),
                b: B(0),
                c: C(0),
                d: D(0),
            })
            .unwrap()
    });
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
    container.deferred(|deferred| {
        let _ = deferred.add(Other { a: A(1) });
    });
    assert_ne!(
        allocations(|| {
            container.component_iter::<A, _>(|a| a.count());
        }),
        0
    );
}
