//! A vector that keeps up to `N` items inline (a small buffer
//! optimization): views use it for their parts and their lock guards,
//! `Container::component_iter` for the slices it walks, and views for the
//! write batches they commit, so that the common cases allocate nothing.
//!
//! The only `unsafe` code of nalfecs is here: the inline slots are
//! `MaybeUninit`, so that unused ones need no value.

#![allow(unsafe_code)]

use std::mem::MaybeUninit;

/// Up to `N` items are kept inline; once there are more, all of them are
/// moved to a `Vec`. Either way they are one slice, which iterates as fast
/// as a `Vec`'s.
///
/// Invariant: while `spilled` is empty, the items are the first
/// `inline_len` slots of `inline`, which are initialised; the others are
/// not. Once `spilled` holds the items, `inline_len` is 0.
pub(crate) struct InlineVec<T, const N: usize> {
    /// How many of the first slots of `inline` hold items.
    inline_len: usize,
    inline: [MaybeUninit<T>; N],
    /// Every item, once there were more than `N`.
    spilled: Vec<T>,
}

impl<T, const N: usize> InlineVec<T, N> {
    #[inline]
    pub(crate) fn new() -> Self {
        Self {
            inline_len: 0,
            inline: [const { MaybeUninit::uninit() }; N],
            spilled: Vec::new(),
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, item: T) {
        if !self.spilled.is_empty() {
            self.spilled.push(item);
        } else if self.inline_len < N {
            self.inline[self.inline_len].write(item);
            self.inline_len += 1;
        } else {
            self.spill(item);
        }
    }

    /// Moves every item to `spilled`, then adds `item`.
    #[cold]
    fn spill(&mut self, item: T) {
        // Allocated before any item is moved, so that nothing below can
        // panic halfway (pushing within the capacity does not allocate).
        let mut spilled = Vec::with_capacity(N * 2);
        let moved = std::mem::replace(&mut self.inline_len, 0);
        for slot in &self.inline[..moved] {
            // SAFETY: the first `moved` slots hold items (the invariant).
            // `inline_len` is 0 already, so each is read exactly once: no
            // slot is read or dropped again.
            spilled.push(unsafe { slot.assume_init_read() });
        }
        spilled.push(item);
        self.spilled = spilled;
    }

    /// The items, in order.
    #[inline]
    pub(crate) fn as_slice(&self) -> &[T] {
        if self.spilled.is_empty() {
            // SAFETY: the first `inline_len` slots hold items (the
            // invariant), and `MaybeUninit<T>` has the layout of `T`.
            unsafe { std::slice::from_raw_parts(self.inline.as_ptr().cast::<T>(), self.inline_len) }
        } else {
            &self.spilled
        }
    }

    /// The items, in order.
    #[inline]
    pub(crate) fn as_mut_slice(&mut self) -> &mut [T] {
        if self.spilled.is_empty() {
            // SAFETY: as in `as_slice`; `&mut self` makes the borrow unique.
            unsafe {
                std::slice::from_raw_parts_mut(
                    self.inline.as_mut_ptr().cast::<T>(),
                    self.inline_len,
                )
            }
        } else {
            &mut self.spilled
        }
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.as_slice().len()
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The items, in order.
    #[inline]
    pub(crate) fn iter(&self) -> std::slice::Iter<'_, T> {
        self.as_slice().iter()
    }

    #[inline]
    pub(crate) fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.as_mut_slice().get_mut(index)
    }

    /// The items, in order.
    #[inline]
    pub(crate) fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.as_mut_slice().iter_mut()
    }

    /// Takes every item out, in order, leaving it empty. The spilled `Vec`
    /// is not kept. Items the returned iterator does not reach are dropped
    /// with it.
    #[inline]
    pub(crate) fn drain(&mut self) -> Drain<'_, T, N> {
        // The drain owns the inline items now: if it is leaked, they are
        // leaked too, but never dropped twice.
        let inline_end = std::mem::replace(&mut self.inline_len, 0);
        let spilled = std::mem::take(&mut self.spilled).into_iter();
        Drain {
            inline: &mut self.inline,
            next: 0,
            inline_end,
            spilled,
        }
    }
}

impl<T, const N: usize> Drop for InlineVec<T, N> {
    fn drop(&mut self) {
        let items: *mut [T] = std::ptr::slice_from_raw_parts_mut(
            self.inline.as_mut_ptr().cast::<T>(),
            self.inline_len,
        );
        // SAFETY: the first `inline_len` slots hold items (the invariant;
        // 0 once spilled), and they are not used again. `spilled` drops its
        // own items.
        unsafe { std::ptr::drop_in_place(items) };
    }
}

impl<T: Clone, const N: usize> Clone for InlineVec<T, N> {
    fn clone(&self) -> Self {
        self.iter().cloned().collect()
    }
}

impl<T, const N: usize> Default for InlineVec<T, N> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> FromIterator<T> for InlineVec<T, N> {
    #[inline]
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut vec = Self::new();
        for item in items {
            vec.push(item);
        }
        vec
    }
}

/// The items taken out by [`InlineVec::drain`], in order.
pub(crate) struct Drain<'v, T, const N: usize> {
    inline: &'v mut [MaybeUninit<T>; N],
    /// The next inline slot to take; the slots before it are taken.
    next: usize,
    /// The slots from `next` up to here hold items no one else drops.
    inline_end: usize,
    spilled: std::vec::IntoIter<T>,
}

impl<T, const N: usize> Iterator for Drain<'_, T, N> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        if self.next < self.inline_end {
            let slot = &self.inline[self.next];
            self.next += 1;
            // SAFETY: slots `next..inline_end` hold items only this drain
            // owns; `next` has moved past this one, so it is read once.
            Some(unsafe { slot.assume_init_read() })
        } else {
            self.spilled.next()
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.inline_end - self.next + self.spilled.len();
        (left, Some(left))
    }
}

impl<T, const N: usize> Drop for Drain<'_, T, N> {
    fn drop(&mut self) {
        let left = std::mem::replace(&mut self.next, self.inline_end);
        for slot in &mut self.inline[left..self.inline_end] {
            // SAFETY: slots `left..inline_end` hold items only this drain
            // owns, not taken yet; `next` has moved past them, so each is
            // dropped once. `spilled` drops its own items.
            unsafe { slot.assume_init_drop() };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use super::InlineVec;

    #[test]
    fn keeps_every_item_in_order_when_it_outgrows_its_inline_slots() {
        let mut vec: InlineVec<u32, 2> = (1..=5).collect();
        assert_eq!(vec.len(), 5);
        assert_eq!(vec.as_slice().first(), Some(&1));
        assert_eq!(vec.as_slice().get(4), Some(&5));
        assert_eq!(vec.as_slice().get(5), None);
        *vec.get_mut(3).unwrap() = 40;
        assert_eq!(vec.as_slice(), [1, 2, 3, 40, 5]);
        assert_eq!(vec.iter_mut().count(), 5);
    }

    #[test]
    fn short_ones_stay_inline() {
        let vec: InlineVec<u32, 4> = (1..=4).collect();
        assert!(vec.spilled.is_empty());
        assert_eq!(vec.as_slice(), [1, 2, 3, 4]);
    }

    #[test]
    fn drain_takes_every_item_in_order() {
        let mut short: InlineVec<u32, 4> = (1..=3).collect();
        assert_eq!(short.drain().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(short.len(), 0);
        let mut long: InlineVec<u32, 2> = (1..=5).collect();
        assert_eq!(long.drain().collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        assert_eq!(long.len(), 0);
        long.push(9);
        assert_eq!(long.as_slice(), [9]);
    }

    /// Counts how many times it was dropped.
    struct Counted(Rc<Cell<usize>>);

    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    fn counted(drops: &Rc<Cell<usize>>, n: usize) -> impl Iterator<Item = Counted> + '_ {
        (0..n).map(|_| Counted(drops.clone()))
    }

    /// Every item is dropped exactly once, however it leaves: with the
    /// vector, out of a drain, or with a drain dropped halfway.
    #[test]
    fn every_item_is_dropped_once() {
        for n in [0, 1, 3, 4, 5, 9] {
            let drops = Rc::new(Cell::new(0));
            let vec: InlineVec<Counted, 4> = counted(&drops, n).collect();
            drop(vec);
            assert_eq!(drops.get(), n, "dropped with the vector: {n}");

            let drops = Rc::new(Cell::new(0));
            let mut vec: InlineVec<Counted, 4> = counted(&drops, n).collect();
            for item in vec.drain() {
                drop(item);
            }
            assert_eq!(drops.get(), n, "taken out by a drain: {n}");
            drop(vec);
            assert_eq!(drops.get(), n, "and not again with the vector: {n}");

            let drops = Rc::new(Cell::new(0));
            let mut vec: InlineVec<Counted, 4> = counted(&drops, n).collect();
            let mut drain = vec.drain();
            let taken = drain.next();
            drop(drain);
            drop(taken);
            assert_eq!(drops.get(), n, "a drain dropped halfway: {n}");
            vec.push(Counted(drops.clone()));
            drop(vec);
            assert_eq!(drops.get(), n + 1, "the vector works on: {n}");
        }
    }

    /// Items that need no `Default`, and are not `Copy`.
    #[test]
    fn holds_items_without_default() {
        struct NoDefault(String);
        let mut vec: InlineVec<NoDefault, 2> = InlineVec::new();
        vec.push(NoDefault("a".into()));
        vec.push(NoDefault("b".into()));
        vec.push(NoDefault("c".into()));
        let joined: String = vec.drain().map(|item| item.0).collect();
        assert_eq!(joined, "abc");
    }
}
