use std::{
    any::{Any, TypeId},
    marker::PhantomData,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use parking_lot::Mutex;

use crate::{
    ComponentList, Object, ObjectContainerIndex, ObjectIndex, ObjectIndexInObjectContainer,
};

/// A removed object without its type.
pub(crate) trait ErasedObject: Any + Send + Sync {
    /// The component of the type `component_type`, if the object has one.
    fn component(&self, component_type: TypeId) -> Option<&dyn Any>;
}

impl<T: Object> ErasedObject for T {
    fn component(&self, component_type: TypeId) -> Option<&dyn Any> {
        Object::component(self, component_type)
    }
}

/// One removed object, as the subscribers get it.
#[derive(Clone)]
struct Removal {
    index: ObjectIndex,
    /// The object, as its object type.
    object: Arc<dyn ErasedObject>,
}

/// The removals that one subscriber has not drained yet, in the order they were applied.
type Queue = Mutex<Vec<Removal>>;

/// The subscribers to the removals of one object type.
#[derive(Default)]
pub(crate) struct RemovalSubscribers {
    /// False only if `queues` is empty. It lets a removal skip the lock when nobody has
    /// subscribed.
    any: AtomicBool,
    /// The queue of each subscriber, with the index that the subscriber knows the object
    /// container of the object type by. A subscriber that is gone is taken out by the next
    /// removal.
    queues: Mutex<Vec<(Weak<Queue>, ObjectContainerIndex)>>,
}

impl RemovalSubscribers {
    /// Makes `queue` get the removals published from now on. `object_container_index` names
    /// the object container that these are the subscribers of.
    fn subscribe(&self, queue: &Arc<Queue>, object_container_index: ObjectContainerIndex) {
        let mut queues = self.queues.lock();
        queues.push((Arc::downgrade(queue), object_container_index));
        self.any.store(true, Ordering::Release);
    }

    /// Whether a removal may have a subscriber.
    #[inline]
    pub(crate) fn any(&self) -> bool {
        self.any.load(Ordering::Acquire)
    }

    /// Gives the removed `object`, which had the index `index` in its object container, to
    /// every subscriber. It is dropped here if no subscriber is left.
    pub(crate) fn publish(
        &self,
        index: ObjectIndexInObjectContainer,
        object: Arc<dyn ErasedObject>,
    ) {
        {
            let mut queues = self.queues.lock();
            queues.retain(|(queue, object_container_index)| match queue.upgrade() {
                Some(queue) => {
                    queue.lock().push(Removal {
                        index: ObjectIndex::new(*object_container_index, index),
                        object: Arc::clone(&object),
                    });

                    true
                }
                None => false,
            });
            if queues.is_empty() {
                self.any.store(false, Ordering::Release);
            }
        }

        // Without a lock of the subscribers: the `Drop` of the object may subscribe.
        drop(object);
    }
}

/// What a subscriber has received, and where it receives more.
struct Receiver {
    queue: Arc<Queue>,
    /// The removals of the last drain. Its memory goes back to the queue with the next one,
    /// so that a subscriber that drains regularly needs no new memory for the removals.
    drained: Vec<Removal>,
}

impl Receiver {
    fn new() -> Self {
        Self {
            queue: Arc::default(),
            drained: Vec::new(),
        }
    }

    /// The removals since the last call, in the order they were applied.
    fn drain(&mut self) -> std::vec::Drain<'_, Removal> {
        self.drained.clear();
        std::mem::swap(&mut self.drained, &mut *self.queue.lock());

        self.drained.drain(..)
    }
}

/// Receives the removals of the objects of type `T`: see
/// [`Container::subscribe_to_removals_of`](crate::Container::subscribe_to_removals_of).
///
/// Dropping it ends the subscription.
pub struct ObjectRemovals<T> {
    receiver: Receiver,
    _object_type: PhantomData<fn() -> T>,
}

impl<T> ObjectRemovals<T> {
    /// The receiver of a new subscriber of `subscribers`, which are those of the object
    /// container at `object_container_index`.
    pub(crate) fn new(
        object_container_index: ObjectContainerIndex,
        subscribers: &RemovalSubscribers,
    ) -> Self {
        let receiver = Receiver::new();
        subscribers.subscribe(&receiver.queue, object_container_index);

        Self {
            receiver,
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
        self.receiver.drain().filter_map(|removal| {
            // Every removal is of a `T`: the queue is one of the object container of `T`.
            let object: Arc<dyn Any + Send + Sync> = removal.object;
            let object = object.downcast::<T>().ok()?;

            Some(RemovedObject {
                index: removal.index.cast(),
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

/// Receives the removals of the objects that a view descriptor for the list `L` covers: see
/// [`Container::subscribe_to_removals`](crate::Container::subscribe_to_removals).
///
/// Dropping it ends the subscription.
pub struct ViewRemovals<L> {
    receiver: Receiver,
    _component_list: PhantomData<fn() -> L>,
}

impl<L: ComponentList> ViewRemovals<L> {
    /// The receiver of a new subscriber of each of `subscribers`. Each comes with the index
    /// of the object container that they are the subscribers of, and that object container
    /// has every component of the list `L`.
    pub(crate) fn new<'s>(
        subscribers: impl Iterator<Item = (ObjectContainerIndex, &'s RemovalSubscribers)>,
    ) -> Self {
        let receiver = Receiver::new();
        for (object_container_index, subscribers) in subscribers {
            subscribers.subscribe(&receiver.queue, object_container_index);
        }

        Self {
            receiver,
            _component_list: PhantomData,
        }
    }

    /// The objects that were removed since the last call, in the order their removals were
    /// applied. It doesn't wait for removals.
    ///
    /// The removals that the iterator is not asked for are dropped.
    pub fn drain(&mut self) -> impl Iterator<Item = RemovedComponents<L>> + '_ {
        self.receiver.drain().map(|removal| RemovedComponents {
            index: removal.index,
            object: removal.object,
            _component_list: PhantomData,
        })
    }
}

/// A removed object, of which the components of the list `L` can be read.
///
/// The object is shared by the subscribers that received it, and is dropped when the last of
/// them lets go of it.
pub struct RemovedComponents<L> {
    index: ObjectIndex,
    object: Arc<dyn ErasedObject>,
    _component_list: PhantomData<fn() -> L>,
}

impl<L: ComponentList> RemovedComponents<L> {
    /// The index that the object had. It refers to no object any more.
    pub fn index(&self) -> ObjectIndex {
        self.index
    }

    /// The components of the list, as they were when the object was removed.
    pub fn components(&self) -> L::PlainRefs<'_> {
        L::plain_refs(&mut |component_type| self.object.component(component_type))
            .expect("a view descriptor covers only object types that have its components")
    }
}
