//! Writes that apply later: the handles views hand out
//! ([`ObjectRef`], [`ComponentRef`]), the buffers they write to, and the
//! batches those buffers become once committed (see
//! `docs/design/deferred-writes.md`).
//!
//! A view buffers the writes made through its handles, one buffer per read
//! component and object type, and commits them to the object type's queue
//! when it is dropped. Applying a batch writes each target, found by its
//! position at the time of the write if the object is still there, or else
//! by its index.

use std::{
    any::{Any, TypeId},
    cell::RefCell,
    ops::Deref,
    panic::{AssertUnwindSafe, catch_unwind},
};

use parking_lot::Mutex;

use crate::{
    __private::ObjectPositions, ChangeTick, ComponentContainer, ObjectContainerIndex, ObjectIndex,
    ObjectIndexInObjectContainer,
};

/// The object a write is for: its index, and its position when the write was
/// made, which is where it still is unless objects were added or removed
/// since.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Target {
    index: ObjectIndexInObjectContainer,
    position: usize,
}

impl Target {
    pub(crate) fn new(index: ObjectIndexInObjectContainer, position: usize) -> Self {
        Self { index, position }
    }

    /// Where the object is stored now, if it still is.
    #[inline]
    fn position_in(&self, positions: &ObjectPositions) -> Option<usize> {
        if positions.indices().get(self.position) == Some(&self.index) {
            Some(self.position)
        } else {
            positions.position_of(self.index)
        }
    }
}

/// The first panic of the closures of a batch, resumed once the locks are
/// released.
pub(crate) type Panic = Option<Box<dyn Any + Send>>;

/// The writes of one component of one object type, committed by a view:
/// applied while every lock of the object type is held. Dropped after the
/// locks are released, with the values it replaced.
#[doc(hidden)]
pub trait WriteBatch: Send {
    /// The type of the component it writes.
    fn component_type(&self) -> TypeId;

    /// Writes its component container, found in `slots`, whose objects are
    /// stored as `positions` says. Tracked components record `tick`. The
    /// first panic of an `update_later` closure goes to `panic`; the other
    /// writes are applied.
    fn apply(
        &mut self,
        positions: &ObjectPositions,
        slots: &mut crate::bulk::ComponentSlots<'_>,
        tick: ChangeTick,
        panic: &mut Panic,
    );

    /// Drops the writes, and the values they replaced, keeping the room
    /// they took for the next ones.
    fn clear(&mut self);

    /// Itself, to keep in a [`WritePool`].
    fn into_any(self: Box<Self>) -> Box<dyn Any + Send>;
}

/// The `update_later` closures of one closure type, in the order they were
/// made.
struct Updates<T, F> {
    entries: Vec<(Target, Option<F>)>,
    /// The next one to apply.
    next: usize,
    _component: std::marker::PhantomData<fn(&mut T)>,
}

/// [`Updates`] of any closure type.
trait UpdateList<T>: Send {
    fn as_any_mut(&mut self) -> &mut dyn Any;

    /// Drops the closures, keeping the room they took.
    fn clear(&mut self);

    /// Applies the next `count` closures. One that panics does not stop
    /// the others: the first panic goes to `panic`.
    fn apply_run(
        &mut self,
        count: usize,
        positions: &ObjectPositions,
        container: &mut ComponentContainer<T>,
        tick: ChangeTick,
        panic: &mut Panic,
    );
}

impl<T: 'static, F: FnOnce(&mut T) + Send + 'static> UpdateList<T> for Updates<T, F> {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.next = 0;
    }

    fn apply_run(
        &mut self,
        count: usize,
        positions: &ObjectPositions,
        container: &mut ComponentContainer<T>,
        tick: ChangeTick,
        panic: &mut Panic,
    ) {
        let end = self.next + count;
        // One `catch_unwind` for the run, not one per closure: after a
        // panic, the loop goes on with the closure after the one that
        // panicked (`next` moved past it before it was called).
        while self.next < end {
            let run = catch_unwind(AssertUnwindSafe(|| {
                while self.next < end {
                    let (target, update) = &mut self.entries[self.next];
                    self.next += 1;
                    let update = update.take().expect("each closure is applied once");
                    if let Some(position) = target.position_in(positions) {
                        update(container.write_at(position, tick));
                    }
                }
            }));
            if let Err(error) = run {
                panic.get_or_insert(error);
            }
        }
    }
}

/// Where a write went: the `set_later` values, or one of the lists of
/// `update_later` closures.
#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Sets,
    Updates(u16),
}

/// The writes made through the handles of one component of one view part.
/// Stores the closures of each closure type in a list of their own, so a
/// write costs a push, never an allocation of its own.
pub struct ComponentWrites<T> {
    sets: Vec<(Target, T)>,
    /// The next `sets` entry to apply.
    next_set: usize,
    updates: Vec<(TypeId, Box<dyn UpdateList<T>>)>,
    /// The list the last `update_later` went to: usually the next one goes
    /// there too.
    last_update: Option<(TypeId, u16)>,
    /// Which list the writes went to, in the order they were made: runs of
    /// writes to one list, as the list and the length of the run.
    log: Vec<(List, u32)>,
}

impl<T> Default for ComponentWrites<T> {
    fn default() -> Self {
        Self {
            sets: Vec::new(),
            next_set: 0,
            updates: Vec::new(),
            last_update: None,
            log: Vec::new(),
        }
    }
}

impl<T> ComponentWrites<T> {
    /// Records that a write went to `list`.
    #[inline]
    fn log(&mut self, list: List) {
        match self.log.last_mut() {
            Some((last, run)) if *last == list && *run < u32::MAX => *run += 1,
            _ => self.log.push((list, 1)),
        }
    }
}

impl<T: Send + 'static> ComponentWrites<T> {
    #[inline]
    fn set(&mut self, target: Target, value: T) {
        self.sets.push((target, value));
        self.log(List::Sets);
    }

    #[inline]
    fn update<F: FnOnce(&mut T) + Send + 'static>(&mut self, target: Target, update: F) {
        let type_id = TypeId::of::<F>();
        let list = match self.last_update {
            Some((last, list)) if last == type_id => list,
            _ => self.list_of(type_id, || {
                Box::new(Updates::<T, F> {
                    entries: Vec::new(),
                    next: 0,
                    _component: std::marker::PhantomData,
                })
            }),
        };
        self.updates[usize::from(list)]
            .1
            .as_any_mut()
            .downcast_mut::<Updates<T, F>>()
            .expect("the list of this closure type")
            .entries
            .push((target, Some(update)));
        self.log(List::Updates(list));
    }

    /// The list of the closure type `type_id`, made with `new` if there is
    /// none yet.
    #[cold]
    fn list_of(&mut self, type_id: TypeId, new: impl FnOnce() -> Box<dyn UpdateList<T>>) -> u16 {
        let list = match self.updates.iter().position(|(id, _)| *id == type_id) {
            Some(list) => list,
            None => {
                self.updates.push((type_id, new()));
                self.updates.len() - 1
            }
        };
        let list = u16::try_from(list).expect("fewer than 65536 closure types per view");
        self.last_update = Some((type_id, list));
        list
    }

    /// The writes buffered in `buffer`, to commit, if there are any.
    pub(crate) fn take(buffer: &mut ComponentBuffer<T>) -> Option<Box<dyn WriteBatch>> {
        let writes = buffer.get_mut().take()?;
        (!writes.log.is_empty()).then_some(writes as Box<dyn WriteBatch>)
    }
}

impl<T: Send + 'static> WriteBatch for ComponentWrites<T> {
    fn component_type(&self) -> TypeId {
        TypeId::of::<T>()
    }

    fn clear(&mut self) {
        self.sets.clear();
        self.next_set = 0;
        for (_, list) in &mut self.updates {
            list.clear();
        }
        self.log.clear();
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any + Send> {
        self
    }

    fn apply(
        &mut self,
        positions: &ObjectPositions,
        slots: &mut crate::bulk::ComponentSlots<'_>,
        tick: ChangeTick,
        panic: &mut Panic,
    ) {
        let Some(container) = slots
            .iter_mut()
            .find(|(type_id, _)| *type_id == TypeId::of::<T>())
            .and_then(|(_, slot)| match slot {
                crate::bulk::Slot::Mut(container) => {
                    container.downcast_mut::<ComponentContainer<T>>()
                }
                _ => None,
            })
        else {
            return;
        };
        for &(list, run) in &self.log {
            let run = run as usize;
            match list {
                List::Sets => {
                    let end = self.next_set + run;
                    for (target, value) in &mut self.sets[self.next_set..end] {
                        if let Some(position) = target.position_in(positions) {
                            // The replaced value stays in the batch, and is
                            // dropped with it, once the locks are released.
                            std::mem::swap(container.write_at(position, tick), value);
                        }
                    }
                    self.next_set = end;
                }
                List::Updates(list) => {
                    self.updates[usize::from(list)]
                        .1
                        .apply_run(run, positions, container, tick, panic);
                }
            }
        }
    }
}

/// The removals made through the [`ObjectRef`]s of one view part: a list
/// from the [`WritePool`], taken at the first removal.
pub(crate) type Removals = RefCell<Vec<ObjectIndexInObjectContainer>>;

/// The writes made through the [`ComponentRef`]s of one component of one
/// view part: a buffer from the [`WritePool`], taken at the first write.
pub type ComponentBuffer<T> = RefCell<Option<Box<ComponentWrites<T>>>>;

/// The most buffers of each kind a [`WritePool`] keeps.
const MAX_POOLED: usize = 16;

/// The buffers of the writes and removals of an object type's views, kept
/// once applied for the next views, so that writing every frame allocates
/// nothing once they have grown to fit.
#[doc(hidden)]
#[derive(Default)]
pub struct WritePool {
    /// Emptied `ComponentWrites` of any component type.
    batches: Mutex<Vec<Box<dyn Any + Send>>>,
    /// Emptied lists of removals.
    removals: Mutex<Vec<Vec<ObjectIndexInObjectContainer>>>,
    /// Emptied lists of the batches applied together.
    lists: Mutex<Vec<Vec<Box<dyn WriteBatch>>>>,
}

impl WritePool {
    /// An empty buffer for the writes of `T` components.
    fn take_batch<T: Send + 'static>(&self) -> Box<ComponentWrites<T>> {
        let mut batches = self.batches.lock();
        let found = batches
            .iter()
            .position(|batch| batch.is::<ComponentWrites<T>>());
        match found {
            Some(found) => batches
                .swap_remove(found)
                .downcast()
                .expect("checked above"),
            None => Box::default(),
        }
    }

    /// An empty list of removals.
    fn take_removals(&self) -> Vec<ObjectIndexInObjectContainer> {
        self.removals.lock().pop().unwrap_or_default()
    }

    /// Keeps `removals`, emptied.
    pub(crate) fn put_removals(&self, mut removals: Vec<ObjectIndexInObjectContainer>) {
        removals.clear();
        let mut pooled = self.removals.lock();
        if pooled.len() < MAX_POOLED && removals.capacity() > 0 {
            pooled.push(removals);
        }
    }

    /// An empty list for the batches applied together.
    pub fn take_list(&self) -> Vec<Box<dyn WriteBatch>> {
        self.lists.lock().pop().unwrap_or_default()
    }

    /// Empties the applied `batches`, dropping the values they replaced, and
    /// keeps them and their list. Called once the locks are released.
    pub fn recycle(&self, mut batches: Vec<Box<dyn WriteBatch>>) {
        for mut batch in batches.drain(..) {
            batch.clear();
            let mut pooled = self.batches.lock();
            if pooled.len() < MAX_POOLED {
                pooled.push(batch.into_any());
            }
        }
        let mut lists = self.lists.lock();
        if lists.len() < MAX_POOLED && batches.capacity() > 0 {
            lists.push(batches);
        }
    }
}

/// An object of a view: its index, and [`ObjectRef::remove_later`].
/// Compares, orders and hashes like its index.
#[derive(Clone, Copy)]
pub struct ObjectRef<'v> {
    index: ObjectIndex,
    removals: &'v Removals,
    pool: &'v WritePool,
}

impl<'v> ObjectRef<'v> {
    pub(crate) fn new(
        object_container_index: ObjectContainerIndex,
        index: ObjectIndexInObjectContainer,
        removals: &'v Removals,
        pool: &'v WritePool,
    ) -> Self {
        Self {
            index: ObjectIndex::new(object_container_index, index),
            removals,
            pool,
        }
    }

    /// The object's index, which stays valid while it exists.
    #[inline]
    pub fn index(&self) -> ObjectIndex {
        self.index
    }

    /// Removes the object, once the view is dropped: see
    /// [`Container::remove_later`](crate::Container::remove_later).
    #[inline]
    pub fn remove_later(&self) {
        let mut removals = self.removals.borrow_mut();
        if removals.capacity() == 0 {
            *removals = self.pool.take_removals();
        }
        removals.push(self.index.object_index_in_object_container);
    }
}

impl From<ObjectRef<'_>> for ObjectIndex {
    fn from(object: ObjectRef<'_>) -> Self {
        object.index
    }
}

impl std::fmt::Debug for ObjectRef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.index.fmt(f)
    }
}

impl PartialEq for ObjectRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl Eq for ObjectRef<'_> {}

impl PartialEq<ObjectIndex> for ObjectRef<'_> {
    fn eq(&self, other: &ObjectIndex) -> bool {
        self.index == *other
    }
}

impl PartialEq<ObjectRef<'_>> for ObjectIndex {
    fn eq(&self, other: &ObjectRef<'_>) -> bool {
        *self == other.index
    }
}

impl PartialOrd for ObjectRef<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ObjectRef<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.index.cmp(&other.index)
    }
}

impl std::hash::Hash for ObjectRef<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

/// A component of an object of a view: reads like `&T`, and writes later,
/// with [`ComponentRef::set_later`] and [`ComponentRef::update_later`].
///
/// It is `Copy`, like `&T`, so `.clone()` copies the handle: clone the
/// component with `.get().clone()`.
pub struct ComponentRef<'v, T> {
    value: &'v T,
    writes: &'v ComponentBuffer<T>,
    pool: &'v WritePool,
    target: Target,
}

impl<T> Clone for ComponentRef<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ComponentRef<'_, T> {}

impl<'v, T> ComponentRef<'v, T> {
    /// The component's value, for as long as the view is held.
    #[inline]
    pub fn get(&self) -> &'v T {
        self.value
    }
}

impl<T: Send + 'static> ComponentRef<'_, T> {
    /// Calls `write` with the view's buffer of this component, taken from
    /// the pool at the first write.
    #[inline]
    fn buffer(&self, write: impl FnOnce(&mut ComponentWrites<T>)) {
        let mut buffer = self.writes.borrow_mut();
        let writes = buffer.get_or_insert_with(|| self.pool.take_batch());
        write(writes);
    }

    /// Replaces the component's value with `value`, once the view is
    /// dropped and the write is applied. Nothing happens if the object is
    /// removed by then.
    ///
    /// The new value must not depend on the old one: two writes computed
    /// from the same old value lose one of the changes. Use
    /// [`ComponentRef::update_later`] for those.
    #[inline]
    pub fn set_later(&self, value: T) {
        self.buffer(|writes| writes.set(self.target, value));
    }

    /// Calls `update` with the component's value as it is when the write is
    /// applied, once the view is dropped. Nothing happens if the object is
    /// removed by then.
    ///
    /// `update` runs on whichever thread applies the write, while the
    /// object type is locked for writing: keep it short. Locking anything
    /// from it would wait for itself, so it panics instead; queuing works.
    /// If it panics, the other writes are still applied, and the panic is
    /// resumed afterwards.
    #[inline]
    pub fn update_later(&self, update: impl FnOnce(&mut T) + Send + 'static) {
        self.buffer(|writes| writes.update(self.target, update));
    }
}

impl<T> Deref for ComponentRef<'_, T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        self.value
    }
}

impl<T> AsRef<T> for ComponentRef<'_, T> {
    fn as_ref(&self) -> &T {
        self.value
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for ComponentRef<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.fmt(f)
    }
}

/// Compares the component, like `&T` does: with anything it compares with.
impl<T: PartialEq<U>, U> PartialEq<U> for ComponentRef<'_, T> {
    fn eq(&self, other: &U) -> bool {
        *self.value == *other
    }
}

/// The components of a read component of a view part, with the buffer its
/// writes go to.
#[doc(hidden)]
pub struct ReadComponents<'b, T> {
    container: &'b ComponentContainer<T>,
    writes: &'b ComponentBuffer<T>,
    pool: &'b WritePool,
    indices: &'b [ObjectIndexInObjectContainer],
}

impl<T> Clone for ReadComponents<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ReadComponents<'_, T> {}

impl<'b, T> ReadComponents<'b, T> {
    pub(crate) fn new(
        container: &'b ComponentContainer<T>,
        writes: &'b ComponentBuffer<T>,
        pool: &'b WritePool,
        indices: &'b [ObjectIndexInObjectContainer],
    ) -> Self {
        Self {
            container,
            writes,
            pool,
            indices,
        }
    }

    /// The component container.
    #[inline(always)]
    pub fn container(&self) -> &'b ComponentContainer<T> {
        self.container
    }

    /// The component of each object, in storage order.
    #[inline]
    pub fn iter(
        self,
    ) -> impl ExactSizeIterator<Item = ComponentRef<'b, T>> + DoubleEndedIterator + use<'b, T> {
        let (writes, pool) = (self.writes, self.pool);
        self.container
            .as_slice()
            .iter()
            .zip(self.indices)
            .enumerate()
            .map(move |(position, (value, &index))| ComponentRef {
                value,
                writes,
                pool,
                target: Target::new(index, position),
            })
    }

    /// The component of the object at `position`.
    #[inline]
    pub fn get(self, position: usize) -> Option<ComponentRef<'b, T>> {
        Some(ComponentRef {
            value: self.container.get(position)?,
            writes: self.writes,
            pool: self.pool,
            target: Target::new(*self.indices.get(position)?, position),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::__private::Token;

    fn index(slot: usize) -> ObjectIndexInObjectContainer {
        ObjectIndexInObjectContainer { slot, version: 1 }
    }

    /// Three objects, with the values 1, 2 and 3.
    fn stored() -> (ObjectPositions, ComponentContainer<i32>) {
        let token = &Token::new();
        let mut positions = ObjectPositions::default();
        let mut container = ComponentContainer::new();
        for (slot, value) in [1, 2, 3].into_iter().enumerate() {
            positions.__push(token, index(slot), ChangeTick::START);
            container.__push(token, value, ChangeTick::START);
        }
        (positions, container)
    }

    /// Applies `writes` to [`stored`], and returns the values and the panic.
    fn apply(positions: &ObjectPositions, writes: ComponentWrites<i32>) -> (Vec<i32>, Panic) {
        let (_, mut container) = stored();
        let mut panic = None;
        let mut buffer: ComponentBuffer<i32> = RefCell::new(Some(Box::new(writes)));
        let mut batch = ComponentWrites::take(&mut buffer).expect("writes were made");
        let mut slots = [(
            TypeId::of::<i32>(),
            crate::bulk::Slot::Mut(&mut container as &mut dyn Any),
        )];
        batch.apply(positions, &mut slots, ChangeTick::START, &mut panic);
        (container.as_slice().to_vec(), panic)
    }

    #[test]
    fn writes_apply_in_the_order_they_were_made() {
        let (positions, _) = stored();
        let mut writes = ComponentWrites::default();
        writes.update(Target::new(index(0), 0), |value| *value *= 10);
        writes.set(Target::new(index(0), 0), 5);
        writes.update(Target::new(index(0), 0), |value| *value += 1);
        writes.update(Target::new(index(2), 2), |value| *value *= 10);
        assert_eq!(apply(&positions, writes).0, [6, 2, 30]);
    }

    #[test]
    fn updates_see_each_other_s_results() {
        let (positions, _) = stored();
        let mut writes = ComponentWrites::default();
        for damage in [3, 3] {
            writes.update(Target::new(index(1), 1), move |value| *value -= damage);
        }
        assert_eq!(apply(&positions, writes).0, [1, -4, 3]);
    }

    #[test]
    fn closures_of_one_type_share_a_list() {
        let mut writes = ComponentWrites::<i32>::default();
        for position in 0..3 {
            writes.update(Target::new(index(position), position), |value| *value += 1);
        }
        writes.update(Target::new(index(0), 0), |value| *value -= 1);
        assert_eq!(writes.updates.len(), 2);
        // Three writes to the first list, then one to the second.
        assert_eq!(writes.log.len(), 2);
    }

    #[test]
    fn moved_objects_are_found_by_index_and_removed_ones_skipped() {
        let token = &Token::new();
        let (mut positions, _) = stored();
        // The first object is removed: the last one moves into its place.
        positions.__swap_remove(token, index(0));
        let mut writes = ComponentWrites::default();
        writes.set(Target::new(index(2), 2), 30);
        writes.set(Target::new(index(0), 0), 10);
        // Positions 0 and 2 of the container: only position 0 is written,
        // with the object that moved there.
        assert_eq!(apply(&positions, writes).0, [30, 2, 3]);
    }

    #[test]
    fn a_panicking_closure_does_not_stop_the_others() {
        let (positions, _) = stored();
        let mut writes = ComponentWrites::default();
        writes.update(Target::new(index(0), 0), |_| panic!("boom"));
        writes.set(Target::new(index(1), 1), 20);
        let (values, panic) = apply(&positions, writes);
        assert_eq!(values, [1, 20, 3]);
        assert!(panic.is_some());
    }

    #[test]
    fn nothing_to_commit_without_writes() {
        assert!(ComponentWrites::<i32>::take(&mut RefCell::new(None)).is_none());
        let mut empty: ComponentBuffer<i32> = RefCell::new(Some(Box::default()));
        assert!(ComponentWrites::take(&mut empty).is_none());
    }

    #[test]
    fn the_pool_hands_back_emptied_buffers() {
        let pool = WritePool::default();
        let mut writes = pool.take_batch::<i32>();
        writes.set(Target::new(index(0), 0), 1);
        writes.update(Target::new(index(0), 0), |value| *value += 1);
        let capacity = writes.sets.capacity();
        let mut list = pool.take_list();
        list.push(writes);
        pool.recycle(list);

        let again = pool.take_batch::<i32>();
        assert!(again.log.is_empty() && again.sets.is_empty());
        assert_eq!(again.sets.capacity(), capacity, "the room is kept");
        assert_eq!(again.updates.len(), 1, "the closure list is kept");
        // Another component type gets a buffer of its own.
        assert!(pool.take_batch::<u8>().sets.capacity() == 0);
    }
}
