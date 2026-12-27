use crate::{
    ComponentList, ObjectContainerIndex, ObjectIndex, ObjectIndexInObjectContainer,
    apply_scope::ApplyScope, tick::Tick,
};

/// Some objects of one object type, with their components of the list `L` for writing.
///
/// [`Container::bulk_update_split_blocking`](crate::Container::bulk_update_split_blocking) gives
/// all objects of an object type as one chunk. [`chunks`](Self::chunks) splits a chunk into smaller
/// ones, and each can go to another thread.
pub struct ChunkMut<'a, L: ComponentList> {
    object_container_index: ObjectContainerIndex,
    /// The index of each object, in the order of their components.
    indices: &'a [ObjectIndexInObjectContainer],
    slices: L::SlicesMut<'a>,
    /// What is written through the chunk counts as changed at this tick.
    tick: Tick,
}

impl<'a, L: ComponentList> ChunkMut<'a, L> {
    /// The objects with the indices `indices` and the components `slices`.
    pub(crate) fn new(
        object_container_index: ObjectContainerIndex,
        indices: &'a [ObjectIndexInObjectContainer],
        slices: L::SlicesMut<'a>,
        tick: Tick,
    ) -> Self {
        Self {
            object_container_index,
            indices,
            slices,
            tick,
        }
    }

    /// The number of objects.
    pub fn len(&self) -> usize {
        self.indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Splits the objects into at most `chunks` chunks of about the same size, and into one
    /// if `chunks` is 0. No chunk is empty, so fewer objects than `chunks` give a chunk each.
    pub fn chunks(self, chunks: usize) -> ChunksMut<'a, L> {
        ChunksMut {
            rest: Some(self),
            chunks_left: chunks.max(1),
        }
    }

    /// Calls `update` for each object of the chunk, with the object's index and its components
    /// for writing.
    ///
    /// The object type is locked for writing while the chunk exists, so entering a session in
    /// `update` panics, on whichever thread the chunk is.
    pub fn for_each(mut self, mut update: impl for<'m> FnMut(ObjectIndex, L::Muts<'m>)) {
        // The mark makes what would wait for the object type's lock forever panic instead.
        // The thread that was given the object type's chunk has it already.
        let _scope = ApplyScope::try_enter();

        for (position, index) in self.indices.iter().enumerate() {
            if let Some(components) = L::muts(&mut self.slices, position, self.tick) {
                update(
                    ObjectIndex::new(self.object_container_index, *index),
                    components,
                );
            }
        }
    }

    /// The first `mid` objects, and the rest.
    fn split_at(self, mid: usize) -> (Self, Self) {
        let (indices, rest_of_indices) = self.indices.split_at(mid.min(self.indices.len()));
        let (slices, rest_of_slices) = L::split_slices_mut(self.slices, mid);

        (
            Self {
                indices,
                slices,
                ..self
            },
            Self {
                indices: rest_of_indices,
                slices: rest_of_slices,
                ..self
            },
        )
    }
}

/// The chunks that [`ChunkMut::chunks`] splits a chunk into.
pub struct ChunksMut<'a, L: ComponentList> {
    /// The objects that no chunk has got yet. `None` only while a chunk is split off.
    rest: Option<ChunkMut<'a, L>>,
    /// The number of chunks that are left to split those into.
    chunks_left: usize,
}

impl<'a, L: ComponentList> Iterator for ChunksMut<'a, L> {
    type Item = ChunkMut<'a, L>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.chunks_left == 0 {
            return None;
        }
        let rest = self.rest.take().filter(|rest| !rest.is_empty())?;

        // The objects that are left, spread evenly over the chunks that are left.
        let len = rest.len().div_ceil(self.chunks_left);
        self.chunks_left -= 1;

        let (chunk, rest) = rest.split_at(len);
        self.rest = Some(rest);

        Some(chunk)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let objects = self.rest.as_ref().map_or(0, ChunkMut::len);
        let chunks = objects.min(self.chunks_left);

        (chunks, Some(chunks))
    }
}

impl<L: ComponentList> ExactSizeIterator for ChunksMut<'_, L> {}
