/// Iterator over one component type of every object container, handed out by
/// [`Container::component_iter`](crate::Container::component_iter). Walks
/// the dense component slices one after the other.
pub struct ComponentIter<'v, T> {
    slices: std::vec::IntoIter<&'v [T]>,
    current: std::slice::Iter<'v, T>,
    remaining: usize,
}

impl<'v, T> ComponentIter<'v, T> {
    pub(crate) fn new(slices: Vec<&'v [T]>) -> Self {
        let remaining = slices.iter().map(|slice| slice.len()).sum();
        Self {
            slices: slices.into_iter(),
            current: [].iter(),
            remaining,
        }
    }
}

impl<'v, T> Iterator for ComponentIter<'v, T> {
    type Item = &'v T;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(component) = self.current.next() {
                self.remaining -= 1;
                return Some(component);
            }
            self.current = self.slices.next()?.iter();
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }

    // Lets `for_each`, `sum`, `count`, ... run a plain loop over each slice.
    fn fold<B, F: FnMut(B, Self::Item) -> B>(self, init: B, mut f: F) -> B {
        let accumulated = self.current.fold(init, &mut f);
        self.slices.fold(accumulated, |accumulated, slice| {
            slice.iter().fold(accumulated, &mut f)
        })
    }
}

impl<T> ExactSizeIterator for ComponentIter<'_, T> {}

impl<T> std::iter::FusedIterator for ComponentIter<'_, T> {}

/// Like [`ComponentIter`], with mutable access, handed out by
/// [`Container::component_iter_mut`](crate::Container::component_iter_mut).
pub struct ComponentIterMut<'v, T> {
    slices: std::vec::IntoIter<&'v mut [T]>,
    current: std::slice::IterMut<'v, T>,
    remaining: usize,
}

impl<'v, T> ComponentIterMut<'v, T> {
    pub(crate) fn new(slices: Vec<&'v mut [T]>) -> Self {
        let remaining = slices.iter().map(|slice| slice.len()).sum();
        Self {
            slices: slices.into_iter(),
            current: [].iter_mut(),
            remaining,
        }
    }
}

impl<'v, T> Iterator for ComponentIterMut<'v, T> {
    type Item = &'v mut T;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(component) = self.current.next() {
                self.remaining -= 1;
                return Some(component);
            }
            self.current = self.slices.next()?.iter_mut();
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }

    fn fold<B, F: FnMut(B, Self::Item) -> B>(self, init: B, mut f: F) -> B {
        let accumulated = self.current.fold(init, &mut f);
        self.slices.fold(accumulated, |accumulated, slice| {
            slice.iter_mut().fold(accumulated, &mut f)
        })
    }
}

impl<T> ExactSizeIterator for ComponentIterMut<'_, T> {}

impl<T> std::iter::FusedIterator for ComponentIterMut<'_, T> {}
