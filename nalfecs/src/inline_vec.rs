//! A vector that keeps its first `N` items inline: views use it for their
//! parts and their lock guards, so that locking a view of a few object
//! types and components allocates nothing.

/// The items of an [`InlineVec`], in order.
pub(crate) type IterMut<'s, T> =
    std::iter::Chain<std::slice::IterMut<'s, T>, std::slice::IterMut<'s, T>>;

/// The first `N` items are kept inline, the others in a `Vec`. Unused inline
/// slots hold `T::default()`, which keeps it free of `unsafe`.
pub(crate) struct InlineVec<T, const N: usize> {
    len: usize,
    inline: [T; N],
    spilled: Vec<T>,
}

impl<T: Default, const N: usize> InlineVec<T, N> {
    #[inline]
    pub(crate) fn new() -> Self {
        Self {
            len: 0,
            inline: std::array::from_fn(|_| T::default()),
            spilled: Vec::new(),
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, item: T) {
        if self.len < N {
            self.inline[self.len] = item;
        } else {
            self.spilled.push(item);
        }
        self.len += 1;
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub(crate) fn get(&self, index: usize) -> Option<&T> {
        if index >= self.len {
            None
        } else if index < N {
            Some(&self.inline[index])
        } else {
            self.spilled.get(index - N)
        }
    }

    #[inline]
    pub(crate) fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index >= self.len {
            None
        } else if index < N {
            Some(&mut self.inline[index])
        } else {
            self.spilled.get_mut(index - N)
        }
    }

    /// The items, in order.
    #[inline]
    pub(crate) fn iter_mut(&mut self) -> IterMut<'_, T> {
        let inline = self.len.min(N);
        self.inline[..inline]
            .iter_mut()
            .chain(self.spilled.iter_mut())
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
    fn keeps_the_first_items_inline_and_the_others_in_order() {
        let mut vec: InlineVec<u32, 2> = (1..=5).collect();
        assert_eq!(vec.len(), 5);
        assert_eq!(vec.get(0), Some(&1));
        assert_eq!(vec.get(4), Some(&5));
        assert_eq!(vec.get(5), None);
        *vec.get_mut(3).unwrap() = 40;
        let items: Vec<u32> = vec.iter_mut().map(|item| *item).collect();
        assert_eq!(items, [1, 2, 3, 40, 5]);
    }

    #[test]
    fn short_ones_stay_inline() {
        let mut vec: InlineVec<u32, 4> = (1..=2).collect();
        assert!(vec.spilled.is_empty());
        assert_eq!(vec.iter_mut().count(), 2);
    }
}
