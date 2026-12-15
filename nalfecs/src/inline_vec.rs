//! A vector that keeps up to `N` items inline: views use it for their parts
//! and their lock guards, so that locking a view of one object type with a
//! few components allocates nothing.

/// Up to `N` items are kept inline; once there are more, all of them are
/// moved to a `Vec`. Either way they are one slice, which iterates as fast
/// as a `Vec`'s. Unused inline slots hold `T::default()`, which keeps it free
/// of `unsafe`.
pub(crate) struct InlineVec<T, const N: usize> {
    /// The number of inline items; unused once the items are in `spilled`.
    inline_len: usize,
    inline: [T; N],
    /// Every item, once there were more than `N`.
    spilled: Vec<T>,
}

impl<T: Default, const N: usize> InlineVec<T, N> {
    #[inline]
    pub(crate) fn new() -> Self {
        Self {
            inline_len: 0,
            inline: std::array::from_fn(|_| T::default()),
            spilled: Vec::new(),
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, item: T) {
        if !self.spilled.is_empty() {
            self.spilled.push(item);
        } else if self.inline_len < N {
            self.inline[self.inline_len] = item;
            self.inline_len += 1;
        } else {
            self.spill(item);
        }
    }

    /// Moves every item to `spilled`, then adds `item`.
    #[cold]
    fn spill(&mut self, item: T) {
        let mut spilled = Vec::with_capacity(N * 2);
        spilled.extend(self.inline.iter_mut().map(std::mem::take));
        spilled.push(item);
        self.spilled = spilled;
        self.inline_len = 0;
    }

    /// The items, in order.
    #[inline]
    pub(crate) fn as_slice(&self) -> &[T] {
        if self.spilled.is_empty() {
            &self.inline[..self.inline_len]
        } else {
            &self.spilled
        }
    }

    /// The items, in order.
    #[inline]
    pub(crate) fn as_mut_slice(&mut self) -> &mut [T] {
        if self.spilled.is_empty() {
            &mut self.inline[..self.inline_len]
        } else {
            &mut self.spilled
        }
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.as_slice().len()
    }

    #[inline]
    pub(crate) fn get(&self, index: usize) -> Option<&T> {
        self.as_slice().get(index)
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
}

impl<T: Default, const N: usize> FromIterator<T> for InlineVec<T, N> {
    #[inline]
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut vec = Self::new();
        for item in items {
            vec.push(item);
        }
        vec
    }
}

#[cfg(test)]
mod tests {
    use super::InlineVec;

    #[test]
    fn keeps_every_item_in_order_when_it_outgrows_its_inline_slots() {
        let mut vec: InlineVec<u32, 2> = (1..=5).collect();
        assert_eq!(vec.len(), 5);
        assert_eq!(vec.get(0), Some(&1));
        assert_eq!(vec.get(4), Some(&5));
        assert_eq!(vec.get(5), None);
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
}
