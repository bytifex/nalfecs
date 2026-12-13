use crate::{__private::Token, ObjectIndexInObjectContainer};

/// Where the objects of an object container are stored: position `i` of
/// every component container belongs to `indices()[i]`. Shared by all the
/// component containers of the object container, and only changed together
/// with them, while every lock of the object container is held.
#[derive(Default)]
pub struct ObjectPositions {
    /// The object at each position.
    indices: Vec<ObjectIndexInObjectContainer>,
    /// The position of the object in each index slot, if it is stored.
    positions: Vec<Option<usize>>,
}

impl ObjectPositions {
    pub fn len(&self) -> usize {
        self.indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// The object at each position.
    pub fn indices(&self) -> &[ObjectIndexInObjectContainer] {
        &self.indices
    }

    /// The position of the object at `index`, if it is stored. Stale indices
    /// (of removed objects) have none, even if their slot was reused.
    pub fn position_of(&self, index: ObjectIndexInObjectContainer) -> Option<usize> {
        let position = (*self.positions.get(index.slot())?)?;
        (self.indices[position] == index).then_some(position)
    }

    /// Stores `index` at the end and returns its position. The components
    /// must be pushed to the same position. Only callable by nalfecs.
    ///
    /// # Panics
    ///
    /// If the slot of `index` is already stored.
    #[doc(hidden)]
    pub fn __push(&mut self, _token: &Token, index: ObjectIndexInObjectContainer) -> usize {
        let slot = index.slot();
        if slot >= self.positions.len() {
            self.positions.resize(slot + 1, None);
        }
        assert!(
            self.positions[slot].is_none(),
            "object slot {slot} is already stored"
        );

        let position = self.indices.len();
        self.indices.push(index);
        self.positions[slot] = Some(position);
        position
    }

    /// Removes `index`, moving the last object into its position, and returns
    /// that position, from which the components must be swap-removed too.
    /// Returns `None` if `index` is not stored. Only callable by nalfecs.
    #[doc(hidden)]
    pub fn __swap_remove(
        &mut self,
        _token: &Token,
        index: ObjectIndexInObjectContainer,
    ) -> Option<usize> {
        let position = self.position_of(index)?;
        self.indices.swap_remove(position);
        self.positions[index.slot()] = None;
        if let Some(moved) = self.indices.get(position) {
            self.positions[moved.slot()] = Some(position);
        }
        Some(position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GenerationalSlotMapIndex;

    fn index(slot: usize, version: isize) -> ObjectIndexInObjectContainer {
        ObjectIndexInObjectContainer(GenerationalSlotMapIndex::from_parts(slot, version))
    }

    #[test]
    fn swap_remove_moves_the_last_object() {
        let token = &Token::new();
        let mut positions = ObjectPositions::default();
        assert_eq!(positions.__push(token, index(4, 1)), 0);
        assert_eq!(positions.__push(token, index(0, 1)), 1);
        assert_eq!(positions.__push(token, index(2, 1)), 2);

        assert_eq!(positions.__swap_remove(token, index(4, 1)), Some(0));
        assert_eq!(positions.indices(), [index(2, 1), index(0, 1)]);
        assert_eq!(positions.position_of(index(2, 1)), Some(0));
        assert_eq!(positions.position_of(index(0, 1)), Some(1));
        assert_eq!(positions.position_of(index(4, 1)), None);
        assert_eq!(positions.__swap_remove(token, index(4, 1)), None);
    }

    #[test]
    fn stale_index_is_not_found_after_its_slot_is_reused() {
        let token = &Token::new();
        let mut positions = ObjectPositions::default();
        positions.__push(token, index(0, 1));
        positions.__swap_remove(token, index(0, 1));
        positions.__push(token, index(0, 3));

        assert_eq!(positions.position_of(index(0, 1)), None);
        assert_eq!(positions.__swap_remove(token, index(0, 1)), None);
        assert_eq!(positions.position_of(index(0, 3)), Some(0));
    }

    #[test]
    #[should_panic(expected = "already stored")]
    fn pushing_a_stored_slot_panics() {
        let token = &Token::new();
        let mut positions = ObjectPositions::default();
        positions.__push(token, index(0, 1));
        positions.__push(token, index(0, 1));
    }
}
