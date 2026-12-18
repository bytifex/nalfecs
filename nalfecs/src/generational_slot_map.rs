/// Handle to a value in a [`GenerationalSlotMap`].
///
/// The handle stays valid while its value is alive, even when the value moves
/// inside the map's dense storage. Once the value is released, the handle
/// never resolves again, not even after its slot is reused.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct GenerationalSlotMapIndex {
    index: usize,
    version: isize,
}

impl GenerationalSlotMapIndex {
    pub fn invalid() -> Self {
        Self {
            index: 0,
            version: -1,
        }
    }

    pub fn invalidate(&mut self) -> Self {
        let mut id = Self::invalid();
        std::mem::swap(&mut id, self);

        id
    }
}

/// Bookkeeping for one handle slot. `version` is odd while the slot holds a
/// value and even while it is free; `position` is only meaningful while the
/// slot holds a value.
struct Slot {
    version: isize,
    position: usize,
}

/// A generational slot map that keeps its values densely packed.
///
/// Values live contiguously in insertion order until a removal, which moves
/// the last value into the removed value's position (like [`Vec::swap_remove`]).
/// Iteration therefore walks a plain slice, and handles stay stable through an
/// indirection table.
///
/// Two maps that receive the same sequence of creations and releases keep their
/// values in the same positions; containers that store parallel data rely on this.
pub struct GenerationalSlotMap<T> {
    slots: Vec<Slot>,
    values: Vec<T>,
    /// For every position in `values`, the index of the slot that owns it.
    value_slots: Vec<usize>,
    /// Free slot indices; the most recently freed slot is reused first.
    free_slots: Vec<usize>,
}

impl<T> Default for GenerationalSlotMap<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> GenerationalSlotMap<T> {
    pub fn new() -> Self {
        GenerationalSlotMap {
            slots: Vec::new(),
            values: Vec::new(),
            value_slots: Vec::new(),
            free_slots: Vec::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        GenerationalSlotMap {
            slots: Vec::with_capacity(capacity),
            values: Vec::with_capacity(capacity),
            value_slots: Vec::with_capacity(capacity),
            free_slots: Vec::new(),
        }
    }

    /// The handle the next call to `create_object` will return.
    fn next_index(&self) -> GenerationalSlotMapIndex {
        match self.free_slots.last() {
            Some(&index) => GenerationalSlotMapIndex {
                index,
                version: self.slots[index].version + 1,
            },
            None => GenerationalSlotMapIndex {
                index: self.slots.len(),
                version: 1,
            },
        }
    }

    /// Adds `value` at the end of the dense storage, at position `len() - 1`.
    pub fn create_object(&mut self, value: T) -> GenerationalSlotMapIndex {
        let position = self.values.len();

        let index = match self.free_slots.pop() {
            Some(index) => {
                let slot = &mut self.slots[index];
                slot.version += 1;
                slot.position = position;
                index
            }
            None => {
                self.slots.push(Slot {
                    version: 1,
                    position,
                });
                self.slots.len() - 1
            }
        };

        self.values.push(value);
        self.value_slots.push(index);

        GenerationalSlotMapIndex {
            index,
            version: self.slots[index].version,
        }
    }

    /// Like `create_object`, but builds the value from the handle it will get.
    /// Nothing changes if `f` fails or panics.
    pub fn create_object_with_fn<ErrorType>(
        &mut self,
        f: impl FnOnce(GenerationalSlotMapIndex) -> Result<T, ErrorType>,
    ) -> Result<(GenerationalSlotMapIndex, &T), ErrorType> {
        let expected_index = self.next_index();
        let value = f(expected_index)?;
        let index = self.create_object(value);
        debug_assert_eq!(index, expected_index);

        Ok((
            index,
            self.values
                .last()
                .expect("object should have been created in this method"),
        ))
    }

    pub fn release_object(&mut self, index: GenerationalSlotMapIndex) -> Option<T> {
        self.release_object_with_position(index)
            .map(|(_position, value)| value)
    }

    /// Releases the value and returns it with the position it occupied.
    ///
    /// The last value is moved into that position, exactly as
    /// `Vec::swap_remove(position)` does, so parallel storages can mirror the
    /// removal by calling `swap_remove` with the returned position.
    pub fn release_object_with_position(
        &mut self,
        index: GenerationalSlotMapIndex,
    ) -> Option<(usize, T)> {
        let position = self.position_of(index)?;

        self.slots[index.index].version += 1;
        self.free_slots.push(index.index);

        let value = self.values.swap_remove(position);
        self.value_slots.swap_remove(position);
        if let Some(&moved_slot) = self.value_slots.get(position) {
            self.slots[moved_slot].position = position;
        }

        Some((position, value))
    }

    /// The position of the handle's value in the dense storage.
    pub fn position_of(&self, index: GenerationalSlotMapIndex) -> Option<usize> {
        self.slots
            .get(index.index)
            .filter(|slot| slot.version == index.version)
            .map(|slot| slot.position)
    }

    /// The handle of the value at `position` in the dense storage.
    pub fn index_at(&self, position: usize) -> Option<GenerationalSlotMapIndex> {
        self.value_slots
            .get(position)
            .map(|&index| GenerationalSlotMapIndex {
                index,
                version: self.slots[index].version,
            })
    }

    pub fn get_ref(&self, index: GenerationalSlotMapIndex) -> Option<&T> {
        let position = self.position_of(index)?;
        Some(&self.values[position])
    }

    pub fn get_mut(&mut self, index: GenerationalSlotMapIndex) -> Option<&mut T> {
        let position = self.position_of(index)?;
        Some(&mut self.values[position])
    }

    /// The values in dense order.
    pub fn values(&self) -> &[T] {
        &self.values
    }

    /// The values in dense order.
    pub fn values_mut(&mut self) -> &mut [T] {
        &mut self.values
    }

    /// Iterates over handles and values in dense order.
    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = (GenerationalSlotMapIndex, &T)> + ExactSizeIterator {
        let slots = &self.slots;
        self.value_slots
            .iter()
            .zip(self.values.iter())
            .map(move |(&index, value)| {
                (
                    GenerationalSlotMapIndex {
                        index,
                        version: slots[index].version,
                    },
                    value,
                )
            })
    }

    /// Iterates over handles and values in dense order.
    pub fn iter_mut(
        &mut self,
    ) -> impl DoubleEndedIterator<Item = (GenerationalSlotMapIndex, &mut T)> + ExactSizeIterator
    {
        let slots = &self.slots;
        self.value_slots
            .iter()
            .zip(self.values.iter_mut())
            .map(move |(&index, value)| {
                (
                    GenerationalSlotMapIndex {
                        index,
                        version: slots[index].version,
                    },
                    value,
                )
            })
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The handle of the first value, in dense order, that matches `pred`.
    pub fn find_first_index(&self, pred: impl Fn(&T) -> bool) -> Option<GenerationalSlotMapIndex> {
        let position = self.values.iter().position(pred)?;
        self.index_at(position)
    }
}

#[cfg(test)]
mod tests {
    use crate::infallible::UnwrapInfallible;

    use super::*;

    #[test]
    fn create_release_create() {
        let mut slot_map = GenerationalSlotMap::<String>::new();

        let index0 = slot_map.create_object("item0".to_string());
        let index1 = slot_map.create_object("item1".to_string());
        let index2 = slot_map.create_object("item2".to_string());
        let index3 = slot_map
            .create_object_with_fn(|_index| Ok("item3".to_string()))
            .infallible()
            .0;
        let index4 = slot_map
            .create_object_with_fn(|_index| Ok("item4".to_string()))
            .infallible()
            .0;

        for (i, index) in [index0, index1, index2, index3, index4]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                index,
                GenerationalSlotMapIndex {
                    index: i,
                    version: 1
                }
            );
            assert_eq!(slot_map.get_ref(index).cloned(), Some(format!("item{i}")));
        }

        assert_eq!(slot_map.release_object(index2), Some("item2".to_string()));
        assert_eq!(slot_map.release_object(index1), Some("item1".to_string()));
        assert_eq!(slot_map.release_object(index4), Some("item4".to_string()));

        // The most recently freed slot is reused first.
        let index5 = slot_map.create_object("item5".to_string());
        assert_eq!(
            index5,
            GenerationalSlotMapIndex {
                index: 4,
                version: 3
            }
        );
        assert_eq!(slot_map.get_ref(index5).cloned(), Some("item5".to_string()));
        assert_eq!(slot_map.get_ref(index4), None);
    }

    #[test]
    fn create_with_fn_receives_its_own_index() {
        let mut slot_map = GenerationalSlotMap::<GenerationalSlotMapIndex>::new();

        let first = slot_map.create_object_with_fn(Ok).infallible().0;
        let _second = slot_map.create_object_with_fn(Ok).infallible().0;
        assert_eq!(slot_map.get_ref(first), Some(&first));

        slot_map.release_object(first);
        let (reused, value) = slot_map.create_object_with_fn(Ok).infallible();
        assert_eq!(*value, reused);
        assert_eq!(slot_map.get_ref(reused), Some(&reused));
    }

    #[test]
    fn create_with_fn_failure_changes_nothing() {
        let mut slot_map = GenerationalSlotMap::<String>::new();
        let index0 = slot_map.create_object("item0".to_string());
        slot_map.release_object(index0);

        let result = slot_map.create_object_with_fn(|_index| Err::<String, _>("failed"));
        assert!(result.is_err());
        assert!(slot_map.is_empty());

        let index1 = slot_map.create_object("item1".to_string());
        assert_eq!(
            index1,
            GenerationalSlotMapIndex {
                index: 0,
                version: 3
            }
        );
    }

    #[test]
    fn accessing_released_object() {
        let mut slot_map = GenerationalSlotMap::<String>::new();

        let _index0 = slot_map.create_object("item0".to_string());
        let index1 = slot_map.create_object("item1".to_string());
        let index2 = slot_map.create_object("item2".to_string());
        let _index3 = slot_map
            .create_object_with_fn(|_index| Ok("item3".to_string()))
            .infallible()
            .0;
        let index4 = slot_map
            .create_object_with_fn(|_index| Ok("item4".to_string()))
            .infallible()
            .0;

        assert_eq!(slot_map.len(), 5);

        assert_eq!(slot_map.release_object(index2), Some("item2".to_string()));
        assert_eq!(slot_map.release_object(index1), Some("item1".to_string()));
        assert_eq!(slot_map.release_object(index4), Some("item4".to_string()));

        assert_eq!(slot_map.len(), 2);

        assert_eq!(slot_map.get_ref(index1), None);
        assert_eq!(slot_map.get_ref(index2), None);
        assert_eq!(slot_map.get_ref(index4), None);

        assert_eq!(slot_map.get_mut(index1), None);
        assert_eq!(slot_map.get_mut(index2), None);
        assert_eq!(slot_map.get_mut(index4), None);
    }

    #[test]
    fn releasing_invalid_index() {
        let mut slot_map = GenerationalSlotMap::<String>::new();

        let _index0 = slot_map.create_object("item0".to_string());
        let index1 = slot_map.create_object("item1".to_string());

        assert_eq!(slot_map.release_object(index1), Some("item1".to_string()));
        assert!(slot_map.release_object(index1).is_none());
        assert!(
            slot_map
                .release_object(GenerationalSlotMapIndex::invalid())
                .is_none()
        );

        // A stale handle must not release the object that reused its slot.
        let index2 = slot_map.create_object("item2".to_string());
        assert!(slot_map.release_object(index1).is_none());
        assert_eq!(slot_map.get_ref(index2).cloned(), Some("item2".to_string()));
        assert_eq!(slot_map.len(), 2);
    }

    #[test]
    fn values_stay_dense_and_handles_follow_moved_values() {
        let mut slot_map = GenerationalSlotMap::<String>::new();

        let indices: Vec<_> = (0..5)
            .map(|i| slot_map.create_object(format!("item{i}")))
            .collect();

        // Removing from the middle moves the last value into the hole.
        assert_eq!(
            slot_map.release_object_with_position(indices[1]),
            Some((1, "item1".to_string()))
        );
        assert_eq!(slot_map.values(), ["item0", "item4", "item2", "item3"]);

        // Removing the last value moves nothing.
        assert_eq!(
            slot_map.release_object_with_position(indices[3]),
            Some((3, "item3".to_string()))
        );
        assert_eq!(slot_map.values(), ["item0", "item4", "item2"]);

        for (i, index) in indices.iter().enumerate() {
            let expected = (i != 1 && i != 3).then(|| format!("item{i}"));
            assert_eq!(slot_map.get_ref(*index).cloned(), expected);
        }

        assert_eq!(slot_map.position_of(indices[4]), Some(1));
        assert_eq!(slot_map.index_at(1), Some(indices[4]));
        assert_eq!(slot_map.index_at(3), None);

        // The same sequence of operations on a parallel Vec keeps it in step.
        let mut parallel: Vec<usize> = (0..5).collect();
        parallel.swap_remove(1);
        parallel.swap_remove(3);
        for (position, (index, _value)) in slot_map.iter().enumerate() {
            assert_eq!(slot_map.position_of(index), Some(position));
            assert_eq!(index, indices[parallel[position]]);
        }
    }

    #[test]
    fn iterate_ref_on_empty() {
        let slot_map = GenerationalSlotMap::<String>::new();
        assert_eq!(slot_map.iter().count(), 0);
    }

    #[test]
    fn iterate_mut_on_empty() {
        let mut slot_map = GenerationalSlotMap::<String>::new();
        assert_eq!(slot_map.iter_mut().count(), 0);
    }

    #[test]
    fn iterate_ref() {
        let mut slot_map = GenerationalSlotMap::<String>::new();

        let indices: Vec<_> = (0..5)
            .map(|i| slot_map.create_object(format!("item{i}")))
            .collect();

        let items: Vec<_> = slot_map.iter().collect();
        assert_eq!(items.len(), 5);
        for (i, (index, item)) in items.into_iter().enumerate() {
            assert_eq!(index, indices[i]);
            assert_eq!(*item, format!("item{i}"));
        }

        assert_eq!(
            slot_map.release_object(indices[1]),
            Some("item1".to_string())
        );
        assert_eq!(
            slot_map.release_object(indices[3]),
            Some("item3".to_string())
        );
        assert_eq!(
            slot_map.release_object(indices[4]),
            Some("item4".to_string())
        );

        let items: Vec<_> = slot_map.iter().collect();
        assert_eq!(
            items,
            [
                (indices[0], &"item0".to_string()),
                (indices[2], &"item2".to_string())
            ]
        );
    }

    #[test]
    fn iterate_mut() {
        let mut slot_map = GenerationalSlotMap::<String>::new();

        let indices: Vec<_> = (0..5)
            .map(|i| slot_map.create_object(format!("item{i}")))
            .collect();

        assert_eq!(
            slot_map.release_object(indices[1]),
            Some("item1".to_string())
        );
        assert_eq!(
            slot_map.release_object(indices[3]),
            Some("item3".to_string())
        );
        assert_eq!(
            slot_map.release_object(indices[4]),
            Some("item4".to_string())
        );

        let mut counter = 0;
        for (index, item) in slot_map.iter_mut() {
            assert!(index == indices[0] || index == indices[2]);
            *item = "new value".to_string();
            counter += 1;
        }
        assert_eq!(counter, 2);

        assert_eq!(
            slot_map.get_ref(indices[0]).cloned(),
            Some("new value".to_string())
        );
        assert_eq!(
            slot_map.get_ref(indices[2]).cloned(),
            Some("new value".to_string())
        );
    }

    #[test]
    fn find_first() {
        let mut slot_map = GenerationalSlotMap::<String>::new();

        let index0 = slot_map.create_object("item0".to_string());
        let index1 = slot_map.create_object("item1".to_string());
        let _index2 = slot_map.create_object("item1".to_string());
        let index3 = slot_map.create_object("item2".to_string());
        let _index4 = slot_map.create_object("item2".to_string());
        let _index5 = slot_map.create_object("item2".to_string());

        assert_eq!(
            slot_map.find_first_index(|item| item == "item0"),
            Some(index0)
        );
        assert_eq!(
            slot_map.find_first_index(|item| item == "item1"),
            Some(index1)
        );
        assert_eq!(
            slot_map.find_first_index(|item| item == "item2"),
            Some(index3)
        );
        assert_eq!(slot_map.find_first_index(|item| item == "item3"), None);
    }
}
