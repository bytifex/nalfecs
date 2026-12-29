use std::{
    marker::PhantomData,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use parking_lot::Mutex;

use crate::{ObjectContainerIndex, ObjectIndex, ObjectIndexInObjectContainer};

/// One removed object, as the subscribers of its object type get it.
#[derive(Clone, Copy)]
pub(crate) struct Removal {
    pub(crate) index: ObjectIndexInObjectContainer,
}

/// The removals that one subscriber has not drained yet, in the order they were applied.
type Queue = Mutex<Vec<Removal>>;

/// The subscribers to the removals of one object type.
#[derive(Default)]
pub(crate) struct RemovalSubscribers {
    /// False only if `queues` is empty. It lets a removal skip the lock when nobody has
    /// subscribed.
    any: AtomicBool,
    /// The queue of each subscriber. A subscriber that is gone is taken out by the next
    /// removal.
    queues: Mutex<Vec<Weak<Queue>>>,
}

impl RemovalSubscribers {
    /// Adds a subscriber, and returns the queue that gets the removals published from now on.
    fn subscribe(&self) -> Arc<Queue> {
        let queue = Arc::new(Queue::default());
        let mut queues = self.queues.lock();
        queues.push(Arc::downgrade(&queue));
        self.any.store(true, Ordering::Release);

        queue
    }

    /// Whether a removal may have a subscriber.
    #[inline]
    pub(crate) fn any(&self) -> bool {
        self.any.load(Ordering::Acquire)
    }

    /// Gives `removal` to every subscriber.
    pub(crate) fn publish(&self, removal: Removal) {
        let mut queues = self.queues.lock();
        queues.retain(|queue| match queue.upgrade() {
            Some(queue) => {
                queue.lock().push(removal);

                true
            }
            None => false,
        });
        if queues.is_empty() {
            self.any.store(false, Ordering::Release);
        }
    }
}

/// Receives the removals of the objects of type `T`: see
/// [`Container::subscribe_to_removals_of`](crate::Container::subscribe_to_removals_of).
///
/// Dropping it ends the subscription.
pub struct ObjectRemovals<T> {
    object_container_index: ObjectContainerIndex,
    queue: Arc<Queue>,
    /// The removals of the last [`drain`](Self::drain). Its memory goes back to the queue with
    /// the next one, so that a subscriber that drains regularly stops allocating.
    drained: Vec<Removal>,
    _object_type: PhantomData<fn() -> T>,
}

impl<T> ObjectRemovals<T> {
    /// The receiver of a new subscriber of `subscribers`, which are those of the object
    /// container at `object_container_index`.
    pub(crate) fn new(
        object_container_index: ObjectContainerIndex,
        subscribers: &RemovalSubscribers,
    ) -> Self {
        Self {
            object_container_index,
            queue: subscribers.subscribe(),
            drained: Vec::new(),
            _object_type: PhantomData,
        }
    }

    /// The objects that were removed since the last call, in the order their removals were
    /// applied. It doesn't wait for removals.
    ///
    /// The removals that the iterator is not asked for are dropped.
    pub fn drain(&mut self) -> impl Iterator<Item = RemovedObject<T>> + '_ {
        self.drained.clear();
        std::mem::swap(&mut self.drained, &mut *self.queue.lock());

        let object_container_index = self.object_container_index;
        self.drained.drain(..).map(move |removal| RemovedObject {
            index: ObjectIndex::new(object_container_index, removal.index),
        })
    }
}

/// An object of type `T` that was removed from its container.
pub struct RemovedObject<T> {
    index: ObjectIndex<T>,
}

impl<T> RemovedObject<T> {
    /// The index that the object had. It refers to no object any more.
    pub fn index(&self) -> ObjectIndex<T> {
        self.index
    }
}
