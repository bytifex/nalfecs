use std::{
    any::Any,
    marker::PhantomData,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use parking_lot::Mutex;

use crate::{Object, ObjectContainerIndex, ObjectIndex, ObjectIndexInObjectContainer};

/// One removed object, as the subscribers of its object type get it.
#[derive(Clone)]
pub(crate) struct Removal {
    pub(crate) index: ObjectIndexInObjectContainer,
    /// The object, as its object type.
    pub(crate) object: Arc<dyn Any + Send + Sync>,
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

    /// Gives `removal` to every subscriber. Its object is dropped here if no subscriber is
    /// left.
    pub(crate) fn publish(&self, removal: Removal) {
        {
            let mut queues = self.queues.lock();
            queues.retain(|queue| match queue.upgrade() {
                Some(queue) => {
                    queue.lock().push(removal.clone());

                    true
                }
                None => false,
            });
            if queues.is_empty() {
                self.any.store(false, Ordering::Release);
            }
        }

        // Without a lock of the subscribers: the `Drop` of the object may subscribe.
        drop(removal);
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
}

impl<T: Object> ObjectRemovals<T> {
    /// The objects that were removed since the last call, in the order their removals were
    /// applied. It doesn't wait for removals.
    ///
    /// The removals that the iterator is not asked for are dropped.
    pub fn drain(&mut self) -> impl Iterator<Item = RemovedObject<T>> + '_ {
        self.drained.clear();
        std::mem::swap(&mut self.drained, &mut *self.queue.lock());

        let object_container_index = self.object_container_index;
        self.drained.drain(..).filter_map(move |removal| {
            // Every removal is of a `T`: the queue is one of the object container of `T`.
            let object = removal.object.downcast::<T>().ok()?;

            Some(RemovedObject {
                index: ObjectIndex::new(object_container_index, removal.index),
                object,
            })
        })
    }
}

/// An object of type `T` that was removed from its container.
///
/// The object is shared by the subscribers that received it, and is dropped when the last of
/// them lets go of it.
pub struct RemovedObject<T> {
    index: ObjectIndex<T>,
    object: Arc<T>,
}

impl<T> RemovedObject<T> {
    /// The index that the object had. It refers to no object any more.
    pub fn index(&self) -> ObjectIndex<T> {
        self.index
    }

    /// The object, as it was when it was removed.
    pub fn object(&self) -> &T {
        &self.object
    }

    /// The object, to keep. `Arc::try_unwrap` gives the object itself to the last one that
    /// holds it.
    pub fn into_object(self) -> Arc<T> {
        self.object
    }
}
