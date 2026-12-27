use crate::{
    ComponentList,
    view::{ViewObjectType, ViewObjectTypeIter},
};

/// Some objects of one object type in a [`View`](crate::View), with their components of the
/// list `L`: one of the chunks of [`ViewObjectType::chunks`].
///
/// It can go to another thread, which reads the objects while the session lasts.
pub struct Chunk<'v, L: ComponentList> {
    object_type: ViewObjectType<'v, L>,
    /// The position of the chunk's first object among the objects of the object type.
    start: usize,
    /// The position behind the chunk's last object.
    end: usize,
}

impl<'v, L: ComponentList> Chunk<'v, L> {
    /// The objects of `object_type` at the positions from `start` up to `end`.
    pub(crate) fn new(object_type: ViewObjectType<'v, L>, start: usize, end: usize) -> Self {
        Self {
            object_type,
            start,
            end,
        }
    }

    /// The number of objects.
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Iterates over the objects of the chunk, with their components, as
    /// [`ViewObjectType::iter`] does over all objects.
    pub fn iter(&self) -> ViewObjectTypeIter<'v, L> {
        self.object_type.iter_range(self.start, self.end)
    }

    /// Splits the objects into at most `chunks` chunks of about the same size, and into one
    /// if `chunks` is 0. No chunk is empty, so fewer objects than `chunks` give a chunk each.
    pub fn chunks(&self, chunks: usize) -> Chunks<'v, L> {
        Chunks {
            rest: *self,
            chunks_left: chunks.max(1),
        }
    }
}

impl<L: ComponentList> Clone for Chunk<'_, L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: ComponentList> Copy for Chunk<'_, L> {}

/// The chunks that [`ViewObjectType::chunks`] and [`Chunk::chunks`] split objects into.
pub struct Chunks<'v, L: ComponentList> {
    /// The objects that no chunk has got yet.
    rest: Chunk<'v, L>,
    /// The number of chunks that are left to split those into.
    chunks_left: usize,
}

impl<'v, L: ComponentList> Iterator for Chunks<'v, L> {
    type Item = Chunk<'v, L>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() || self.chunks_left == 0 {
            return None;
        }

        // The objects that are left, spread evenly over the chunks that are left.
        let len = self.rest.len().div_ceil(self.chunks_left);
        self.chunks_left -= 1;

        let mid = self.rest.start + len;
        let chunk = Chunk::new(self.rest.object_type, self.rest.start, mid);
        self.rest.start = mid;

        Some(chunk)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let chunks = self.rest.len().min(self.chunks_left);

        (chunks, Some(chunks))
    }
}

impl<L: ComponentList> ExactSizeIterator for Chunks<'_, L> {}
