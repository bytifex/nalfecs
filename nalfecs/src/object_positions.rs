use crate::{__private::Token, ChangeTick, ObjectIndexInObjectContainer};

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
    /// When the object at each position was added (see [`ChangeTick`]).
    added: Vec<ChangeTick>,
}

impl ObjectPositions {
    /// The number of objects.
    #[inline]
    pub fn len(&self) -> usize {
        self.indices.len()
    }

    /// Whether there are no objects.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// The object at each position.
    #[inline]
    pub fn indices(&self) -> &[ObjectIndexInObjectContainer] {
        &self.indices
    }

    /// When the object at each position was added.
    #[inline]
    pub fn added_ticks(&self) -> &[ChangeTick] {
        &self.added
    }

    /// For each position, whether its object was added after `since`.
    #[inline]
    pub fn added_since(&self, since: ChangeTick) -> impl Iterator<Item = bool> + '_ {
        self.added.iter().map(move |&added| added > since)
    }

    /// The position of the object at `index`, if it is stored. Stale indices
    /// (of removed objects) have none, even if their slot was reused.
    #[inline]
    pub fn position_of(&self, index: ObjectIndexInObjectContainer) -> Option<usize> {
        let position = (*self.positions.get(index.slot)?)?;
        (self.indices[position] == index).then_some(position)
    }

    /// Stores `index`, added at `tick`, at the end and returns its position.
    /// The components must be pushed to the same position. Only callable by
    /// nalfecs.
    ///
    /// # Panics
    ///
    /// If the slot of `index` is already stored.
    #[doc(hidden)]
    #[inline]
    pub fn __push(
        &mut self,
        _token: &Token,
        index: ObjectIndexInObjectContainer,
        tick: ChangeTick,
    ) -> usize {
        let slot = index.slot;
        if slot >= self.positions.len() {
            self.positions.resize(slot + 1, None);
        }
        assert!(
            self.positions[slot].is_none(),
            "object slot {slot} is already stored"
        );

        let position = self.indices.len();
        self.indices.push(index);
        self.added.push(tick);
        self.positions[slot] = Some(position);
        position
    }

    /// Removes `index`, moving the last object into its position, and returns
    /// that position, from which the components must be swap-removed too.
    /// Returns `None` if `index` is not stored. Only callable by nalfecs.
    #[doc(hidden)]
    #[inline]
    pub fn __swap_remove(
        &mut self,
        _token: &Token,
        index: ObjectIndexInObjectContainer,
    ) -> Option<usize> {
        let position = self.position_of(index)?;
        self.indices.swap_remove(position);
        self.added.swap_remove(position);
        self.positions[index.slot] = None;
        if let Some(moved) = self.indices.get(position) {
            self.positions[moved.slot] = Some(position);
        }
        Some(position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn index(slot: usize, version: u64) -> ObjectIndexInObjectContainer {
        ObjectIndexInObjectContainer { slot, version }
    }

    #[test]
    fn swap_remove_moves_the_last_object() {
        let token = &Token::new();
        let mut positions = ObjectPositions::default();
        assert_eq!(positions.__push(token, index(4, 1), ChangeTick::START), 0);
        assert_eq!(positions.__push(token, index(0, 1), ChangeTick::START), 1);
        assert_eq!(positions.__push(token, index(2, 1), ChangeTick::START), 2);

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
        positions.__push(token, index(0, 1), ChangeTick::START);
        positions.__swap_remove(token, index(0, 1));
        positions.__push(token, index(0, 3), ChangeTick::START);

        assert_eq!(positions.position_of(index(0, 1)), None);
        assert_eq!(positions.__swap_remove(token, index(0, 1)), None);
        assert_eq!(positions.position_of(index(0, 3)), Some(0));
    }

    #[test]
    fn added_ticks_move_with_their_objects() {
        let token = &Token::new();
        let ticks = crate::__private::ChangeTicks::default();
        let (first, second, third) = (ticks.next(token), ticks.next(token), ticks.next(token));

        let mut positions = ObjectPositions::default();
        positions.__push(token, index(0, 1), first);
        positions.__push(token, index(1, 1), second);
        positions.__push(token, index(2, 1), third);
        positions.__swap_remove(token, index(0, 1));

        assert_eq!(positions.indices(), [index(2, 1), index(1, 1)]);
        assert_eq!(positions.added_ticks(), [third, second]);
        assert_eq!(
            positions.added_since(second).collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    #[should_panic(expected = "already stored")]
    fn pushing_a_stored_slot_panics() {
        let token = &Token::new();
        let mut positions = ObjectPositions::default();
        positions.__push(token, index(0, 1), ChangeTick::START);
        positions.__push(token, index(0, 1), ChangeTick::START);
    }
}
