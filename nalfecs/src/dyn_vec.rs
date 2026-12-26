use std::{
    alloc::{self, Layout},
    ptr::NonNull,
};

/// Values of different types that share the unsized view `D`, in the order they were pushed.
///
/// It is a `Vec<Box<D>>` without the boxes: the values are stored one after another in one
/// buffer, so pushing allocates nothing once the buffer has grown.
pub(crate) struct DynVec<D: ?Sized> {
    /// The bytes of the values.
    buffer: Buffer,
    /// One entry per value, in the order they were pushed.
    entries: Vec<Entry<D>>,
}

/// Where a value is in the buffer, and how to see it as a `D`.
struct Entry<D: ?Sized> {
    /// The offset of the value from the start of the buffer.
    offset: usize,
    /// The `as_dyn` that the value was pushed with, with the value's type erased. It is only
    /// called with the address of that value.
    as_dyn: unsafe fn(*mut ()) -> *mut D,
}

impl<D: ?Sized> DynVec<D> {
    /// The number of values that the first allocation of the entries has room for.
    ///
    /// With this and [`Buffer::FIRST_SIZE`], a new `DynVec` takes 16 small values with 2
    /// allocations. Growing from the smallest sizes took 7, and one and a half times as
    /// long (rustc 1.100.1).
    const FIRST_ENTRIES: usize = 16;

    pub(crate) const fn new() -> Self {
        Self {
            buffer: Buffer::new(),
            entries: Vec::new(),
        }
    }

    /// Adds `value` after the values pushed before. `as_dyn` is `|value| value`.
    ///
    /// If `as_dyn` returns something else than the whole value, only that is visited and
    /// dropped: the rest of the value is leaked.
    pub(crate) fn push<T>(&mut self, value: T, as_dyn: fn(&mut T) -> &mut D) {
        // Reserved first, so that nothing can panic once the value is in the buffer.
        let additional = if self.entries.capacity() == 0 {
            Self::FIRST_ENTRIES
        } else {
            1
        };
        self.entries.reserve(additional);
        let layout = Layout::new::<T>();
        let offset = self.buffer.reserve(layout);

        // SAFETY: `reserve` made room for a `T` at `offset`, aligned for it. The room is
        // behind the bytes in use, so it holds no other value.
        unsafe {
            self.buffer
                .start
                .as_ptr()
                .add(offset)
                .cast::<T>()
                .write(value)
        };
        self.buffer.len = offset + layout.size();

        // SAFETY: the two function pointer types are ABI-compatible: `&mut T` and `*mut ()`
        // are pointers without metadata, and `&mut D` and `*mut D` are pointers to the same
        // type. That is what the standard library documents for calling a function through
        // a function pointer of another type.
        let as_dyn = unsafe {
            std::mem::transmute::<fn(&mut T) -> &mut D, unsafe fn(*mut ()) -> *mut D>(as_dyn)
        };
        self.entries.push(Entry { offset, as_dyn });
    }

    /// Moves the values of `other` behind the values of `self`, in their order. `other` is
    /// left empty and keeps its memory.
    pub(crate) fn append(&mut self, other: &mut Self) {
        if other.entries.is_empty() {
            return;
        }

        // Reserved first, so that nothing can panic once the values are copied.
        self.entries.reserve(other.entries.len());
        // The values of `other` stay aligned if they move together to an offset that suits
        // the alignment of its buffer.
        let Ok(layout) = Layout::from_size_align(other.buffer.len, other.buffer.layout.align())
        else {
            unreachable!("the bytes in use are part of an allocation with this alignment");
        };
        let base = self.buffer.reserve(layout);

        // SAFETY: `other` has `other.buffer.len` bytes in use from its start, and `reserve`
        // made room for as many at `base`. The two buffers are different allocations. The
        // copy moves the values: `other` gives them up below, without dropping them.
        unsafe {
            other
                .buffer
                .start
                .as_ptr()
                .copy_to_nonoverlapping(self.buffer.start.as_ptr().add(base), other.buffer.len);
        }
        self.buffer.len = base + other.buffer.len;
        other.buffer.len = 0;
        self.entries
            .extend(other.entries.drain(..).map(|entry| Entry {
                offset: base + entry.offset,
                as_dyn: entry.as_dyn,
            }));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut D> {
        let start = self.buffer.start;

        self.entries.iter().map(move |entry| {
            // SAFETY: the entry's value is a valid value of the type that `as_dyn` was pushed
            // for, at `offset` in the buffer. `&mut self` gives exclusive access to it for as
            // long as the returned reference is used, and every entry has a value of its own.
            unsafe { &mut *(entry.as_dyn)(start.as_ptr().add(entry.offset).cast()) }
        })
    }

    /// Drops the values and keeps the memory.
    pub(crate) fn clear(&mut self) {
        let start = self.buffer.start;
        // The values count as gone first, so that a `Drop` that panics leaks the values
        // behind it, and no value is dropped twice.
        self.buffer.len = 0;

        for entry in self.entries.drain(..) {
            // SAFETY: as in `iter_mut`. The value is not used again: its entry is gone, and
            // its bytes no longer count as in use.
            unsafe { (entry.as_dyn)(start.as_ptr().add(entry.offset).cast()).drop_in_place() };
        }
    }
}

impl<D: ?Sized> Default for DynVec<D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D: ?Sized> Drop for DynVec<D> {
    fn drop(&mut self) {
        self.clear();
    }
}

// SAFETY: the values are only reached as a `D`, so sending the `DynVec` sends nothing else
// than `D`s, as sending a `Vec<Box<D>>` does.
unsafe impl<D: ?Sized + Send> Send for DynVec<D> {}

/// The memory of the values: one allocation that grows.
struct Buffer {
    /// The start of the allocation. It is aligned to `layout.align()`, also while nothing is
    /// allocated.
    start: NonNull<u8>,
    /// The size and the alignment of the allocation. Nothing is allocated while the size is 0.
    layout: Layout,
    /// The number of bytes in use, from the start.
    len: usize,
}

impl Buffer {
    /// The size of the first allocation, in bytes.
    const FIRST_SIZE: usize = 512;

    const fn new() -> Self {
        Self {
            start: NonNull::dangling(),
            layout: Layout::new::<()>(),
            len: 0,
        }
    }

    /// Makes room for a value of `layout` behind the bytes in use, and returns its offset.
    /// The bytes in use may move.
    ///
    /// # Panics
    ///
    /// If the buffer would be larger than an allocation can be.
    fn reserve(&mut self, layout: Layout) -> usize {
        let end = self
            .len
            .checked_next_multiple_of(layout.align())
            .and_then(|offset| Some((offset, offset.checked_add(layout.size())?)));
        let Some((offset, end)) = end else {
            panic!("capacity overflow");
        };

        if end > self.layout.size() || layout.align() > self.layout.align() {
            self.grow(end, layout.align());
        }

        offset
    }

    /// Moves the bytes in use to an allocation of at least `min_size` bytes that is aligned
    /// to at least `min_align`.
    #[cold]
    fn grow(&mut self, min_size: usize, min_align: usize) {
        let old = self.layout;
        let size = if min_size > old.size() {
            min_size
                .max(old.size().saturating_mul(2))
                .max(Self::FIRST_SIZE)
        } else {
            old.size()
        };
        let Ok(new) = Layout::from_size_align(size, old.align().max(min_align)) else {
            panic!("capacity overflow");
        };

        let start = if new.size() == 0 {
            // Nothing is allocated and nothing is needed, but values without a size still
            // need an aligned address.
            std::ptr::without_provenance_mut(new.align())
        } else if old.size() > 0 && new.align() == old.align() {
            // SAFETY: `start` was allocated with the layout `old`, and `new` is a valid
            // layout with the same alignment and a size that is not 0.
            unsafe { alloc::realloc(self.start.as_ptr(), old, new.size()) }
        } else {
            // SAFETY: the size of `new` is not 0.
            let start = unsafe { alloc::alloc(new) };
            if !start.is_null() {
                // SAFETY: the `len` bytes in use are part of the old allocation, and fit in
                // the new one, which is at least as large. The old allocation was made with
                // the layout `old`, if it has a size, and is not used again.
                unsafe {
                    self.start.as_ptr().copy_to_nonoverlapping(start, self.len);
                    if old.size() > 0 {
                        alloc::dealloc(self.start.as_ptr(), old);
                    }
                }
            }
            start
        };

        let Some(start) = NonNull::new(start) else {
            alloc::handle_alloc_error(new);
        };
        self.start = start;
        self.layout = new;
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if self.layout.size() > 0 {
            // SAFETY: `start` was allocated with `layout`, and is not used again.
            unsafe { alloc::dealloc(self.start.as_ptr(), self.layout) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    /// What the values are seen as.
    trait Number: Send {
        fn get(&self) -> u64;

        fn add(&mut self, amount: u64);
    }

    /// 1 byte, aligned to 1 byte.
    struct Byte(u8);

    /// 8 bytes, aligned to 8 bytes on most targets.
    struct Word(u64);

    /// 16 bytes, aligned to 16 bytes.
    #[repr(align(16))]
    struct Wide(u64);

    /// Without a size, aligned to 32 bytes.
    #[repr(align(32))]
    struct Nothing;

    /// Counts in `drops` how often it is dropped. The counter is a static, so that a test
    /// that leaks the value leaks no memory.
    struct CountsDrops {
        number: u64,
        drops: &'static AtomicUsize,
    }

    struct PanicsOnDrop;

    impl Number for Byte {
        fn get(&self) -> u64 {
            u64::from(self.0)
        }

        fn add(&mut self, amount: u64) {
            self.0 += amount as u8;
        }
    }

    impl Number for Word {
        fn get(&self) -> u64 {
            self.0
        }

        fn add(&mut self, amount: u64) {
            self.0 += amount;
        }
    }

    impl Number for Wide {
        fn get(&self) -> u64 {
            assert!(std::ptr::from_ref(self).is_aligned());
            self.0
        }

        fn add(&mut self, amount: u64) {
            self.0 += amount;
        }
    }

    impl Number for Nothing {
        fn get(&self) -> u64 {
            assert!(std::ptr::from_ref(self).is_aligned());
            0
        }

        fn add(&mut self, _amount: u64) {}
    }

    impl Number for CountsDrops {
        fn get(&self) -> u64 {
            self.number
        }

        fn add(&mut self, amount: u64) {
            self.number += amount;
        }
    }

    impl Drop for CountsDrops {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    impl Number for PanicsOnDrop {
        fn get(&self) -> u64 {
            0
        }

        fn add(&mut self, _amount: u64) {}
    }

    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("the value panics when it is dropped");
        }
    }

    type Numbers = DynVec<dyn Number>;

    fn numbers_of(numbers: &mut Numbers) -> Vec<u64> {
        numbers.iter_mut().map(|number| number.get()).collect()
    }

    /// Pushes a value that counts its drops in `drops`.
    fn push_counted(numbers: &mut Numbers, number: u64, drops: &'static AtomicUsize) {
        numbers.push(CountsDrops { number, drops }, |number| number);
    }

    #[test]
    fn a_new_dyn_vec_is_empty_and_allocates_nothing() {
        let mut numbers = Numbers::new();

        assert!(numbers.is_empty());
        assert_eq!(numbers_of(&mut numbers), []);
        assert_eq!(numbers.buffer.layout.size(), 0);
    }

    #[test]
    fn values_of_different_sizes_and_alignments_come_back_in_push_order() {
        let mut numbers = Numbers::new();
        numbers.push(Byte(1), |number| number);
        numbers.push(Word(2), |number| number);
        numbers.push(Byte(3), |number| number);
        numbers.push(Wide(4), |number| number);
        numbers.push(Nothing, |number| number);
        numbers.push(Byte(5), |number| number);
        numbers.push(Wide(6), |number| number);

        assert!(!numbers.is_empty());
        assert_eq!(numbers_of(&mut numbers), [1, 2, 3, 4, 0, 5, 6]);
    }

    #[test]
    fn values_without_a_size_need_no_memory() {
        let mut numbers = Numbers::new();
        numbers.push(Nothing, |number| number);
        numbers.push(Nothing, |number| number);

        assert_eq!(numbers_of(&mut numbers), [0, 0]);
        assert_eq!(numbers.buffer.layout.size(), 0);
    }

    #[test]
    fn values_survive_a_buffer_that_grows_and_moves() {
        let mut numbers = Numbers::new();
        for number in 0..1000 {
            numbers.push(Word(number), |number| number);
            // every seventh value changes how the next ones are aligned
            if number % 7 == 0 {
                numbers.push(Byte(0), |number| number);
            }
        }
        // a larger alignment than any value before
        numbers.push(Wide(1000), |number| number);

        let words: Vec<u64> = numbers_of(&mut numbers)
            .into_iter()
            .enumerate()
            .filter_map(|(position, number)| (position == 0 || number != 0).then_some(number))
            .collect();
        assert_eq!(words, (0..=1000).collect::<Vec<u64>>());
    }

    #[test]
    fn changes_through_iter_mut_stay() {
        let mut numbers = Numbers::new();
        numbers.push(Byte(1), |number| number);
        numbers.push(Wide(2), |number| number);

        for number in numbers.iter_mut() {
            number.add(10);
        }

        assert_eq!(numbers_of(&mut numbers), [11, 12]);
    }

    #[test]
    fn clear_drops_every_value_once_and_keeps_the_memory() {
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        let mut numbers = Numbers::new();
        for number in 0..100 {
            push_counted(&mut numbers, number, &DROPS);
        }
        let (start, size) = (numbers.buffer.start, numbers.buffer.layout.size());
        let entries = numbers.entries.capacity();

        numbers.clear();

        assert_eq!(DROPS.load(Ordering::Relaxed), 100);
        assert!(numbers.is_empty());

        for number in 0..100 {
            push_counted(&mut numbers, number, &DROPS);
        }
        assert_eq!(
            (numbers.buffer.start, numbers.buffer.layout.size()),
            (start, size)
        );
        assert_eq!(numbers.entries.capacity(), entries);
        assert_eq!(numbers_of(&mut numbers), (0..100).collect::<Vec<u64>>());
    }

    #[test]
    fn dropping_the_dyn_vec_drops_every_value_once() {
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        let mut numbers = Numbers::new();
        for number in 0..100 {
            push_counted(&mut numbers, number, &DROPS);
        }

        drop(numbers);

        assert_eq!(DROPS.load(Ordering::Relaxed), 100);
    }

    #[test]
    fn a_drop_that_panics_drops_no_value_twice() {
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        let mut numbers = Numbers::new();
        push_counted(&mut numbers, 1, &DROPS);
        numbers.push(PanicsOnDrop, |number| number);
        push_counted(&mut numbers, 2, &DROPS);

        let result = catch_unwind(AssertUnwindSafe(|| numbers.clear()));

        assert!(result.is_err());
        // the value behind the one that panicked is leaked
        assert_eq!(DROPS.load(Ordering::Relaxed), 1);
        assert!(numbers.is_empty());

        push_counted(&mut numbers, 3, &DROPS);
        assert_eq!(numbers_of(&mut numbers), [3]);
        drop(numbers);
        assert_eq!(DROPS.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn append_moves_the_values_behind_the_others_in_their_order() {
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        let mut numbers = Numbers::new();
        numbers.push(Byte(1), |number| number);
        push_counted(&mut numbers, 2, &DROPS);

        let mut others = Numbers::new();
        others.push(Byte(3), |number| number);
        // a larger alignment than any value of `numbers`
        others.push(Wide(4), |number| number);
        others.push(Nothing, |number| number);
        push_counted(&mut others, 5, &DROPS);
        let (start, size) = (others.buffer.start, others.buffer.layout.size());

        numbers.append(&mut others);

        assert_eq!(numbers_of(&mut numbers), [1, 2, 3, 4, 0, 5]);
        assert!(others.is_empty());
        assert_eq!(
            (others.buffer.start, others.buffer.layout.size()),
            (start, size)
        );
        assert_eq!(DROPS.load(Ordering::Relaxed), 0);

        // `others` can be filled again, and no longer owns the values it gave away
        push_counted(&mut others, 6, &DROPS);
        drop(others);
        assert_eq!(DROPS.load(Ordering::Relaxed), 1);
        drop(numbers);
        assert_eq!(DROPS.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn append_takes_values_without_a_size_and_nothing() {
        let mut numbers = Numbers::new();
        numbers.push(Byte(1), |number| number);

        let mut others = Numbers::new();
        numbers.append(&mut others);
        assert_eq!(numbers_of(&mut numbers), [1]);

        others.push(Nothing, |number| number);
        numbers.append(&mut others);
        numbers.push(Byte(2), |number| number);
        assert_eq!(numbers_of(&mut numbers), [1, 0, 2]);
    }

    #[test]
    fn a_value_can_be_seen_as_one_of_its_fields() {
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        let mut numbers = Numbers::new();
        numbers.push(
            (
                Byte(1),
                CountsDrops {
                    number: 2,
                    drops: &DROPS,
                },
            ),
            |(byte, _counted)| byte,
        );

        assert_eq!(numbers_of(&mut numbers), [1]);
        drop(numbers);
        // only the field is dropped, the rest of the value is leaked
        assert_eq!(DROPS.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn is_send_if_the_values_are() {
        fn assert_send<T: Send>() {}

        assert_send::<Numbers>();
    }
}
