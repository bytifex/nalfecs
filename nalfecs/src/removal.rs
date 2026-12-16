//! Subscriptions to removed objects.
//!
//! A subscriber receives every object removed from the object types its
//! read-only view descriptor covers, as a [`RemovedObject`]. The object is
//! shared by all the subscribers that received it, and dropped once the
//! last of them drops it. Without subscribers, it is dropped when its
//! removal is applied.

use std::{
    any::{Any, TypeId},
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
    task::{Context, Poll, Waker},
};

use crate::{
    __private::Token,
    ObjectContainerIndex, ObjectIndex, ObjectIndexInObjectContainer,
    sync::{AtomicBool, Mutex, MutexGuard, Ordering},
};

/// An object whose components can be read by type: implemented for the
/// structs marked `#[nalfecs::object]`.
pub trait ObjectComponents: Any + Send + Sync {
    /// The component of type `type_id`, if the object has one.
    fn component(&self, type_id: TypeId) -> Option<&dyn Any>;
}

/// An object removed from a [`Container`](crate::Container), received
/// through a [`RemovalReceiver`]. Its components can only be read. The
/// object is dropped once every subscriber has dropped its `RemovedObject`:
/// its destructor runs wherever the last one is dropped, which can be
/// another thread or an async task.
#[derive(Clone)]
pub struct RemovedObject {
    index: ObjectIndex,
    object: Arc<dyn ObjectComponents>,
}

impl RemovedObject {
    /// The index the object had. It no longer finds anything.
    pub fn index(&self) -> ObjectIndex {
        self.index
    }

    /// The object's `T` component, if its object type has one: any of its
    /// components, not only the ones of the subscription's view descriptor
    /// (which only selects the object types).
    pub fn component<T: 'static>(&self) -> Option<&T> {
        self.object.component(TypeId::of::<T>())?.downcast_ref()
    }
}

impl std::fmt::Debug for RemovedObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemovedObject")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

/// The subscribers of one object container, which its applied removals are
/// published to.
pub struct RemovalSubscribers {
    object_container_index: ObjectContainerIndex,
    /// Dropped receivers are cleaned up when subscribing and publishing.
    subscribers: Mutex<Vec<Weak<Queue>>>,
    /// Whether `subscribers` is not empty, so publishing without subscribers
    /// costs no lock. Updated under the lock.
    has_subscribers: AtomicBool,
}

impl RemovalSubscribers {
    pub(crate) fn new(object_container_index: ObjectContainerIndex) -> Self {
        Self {
            object_container_index,
            subscribers: Mutex::new(Vec::new()),
            has_subscribers: AtomicBool::new(false),
        }
    }

    /// Whether anyone may be waiting for removals of this object type: no
    /// lock taken. It can still say so after the last receiver is dropped,
    /// until the next batch is published.
    pub(crate) fn has_subscribers(&self) -> bool {
        self.has_subscribers.load(Ordering::Acquire)
    }

    pub(crate) fn subscribe(&self, queue: &Arc<Queue>) {
        let mut subscribers = self.subscribers.lock();
        // Also here, not only when publishing: an object type without
        // removals would otherwise keep every ended subscription.
        subscribers.retain(|subscriber| subscriber.strong_count() > 0);
        subscribers.push(Arc::downgrade(queue));
        self.has_subscribers.store(true, Ordering::Release);
    }

    /// Starts publishing a batch of applied removals, if there is any and
    /// anyone to publish it to: called while the object container's locks
    /// are still held. Until it is published, the next batch cannot
    /// be published, so batches arrive in the order they were applied, and
    /// nobody can subscribe, so subscribers only receive the batches applied
    /// after they subscribed.
    #[inline]
    pub fn start_publishing(&self, _token: &Token, any_removed: bool) -> Option<Publishing<'_>> {
        // Without subscribers now, the batch is not published: a
        // subscription made later comes after the batch was applied.
        if !any_removed || !self.has_subscribers.load(Ordering::Acquire) {
            return None;
        }
        let mut subscribers = self.subscribers.lock();
        subscribers.retain(|subscriber| subscriber.strong_count() > 0);
        self.has_subscribers
            .store(!subscribers.is_empty(), Ordering::Release);
        Some(Publishing {
            object_container_index: self.object_container_index,
            subscribers,
        })
    }
}

/// A batch of removals being published: see
/// [`RemovalSubscribers::start_publishing`].
pub struct Publishing<'a> {
    object_container_index: ObjectContainerIndex,
    subscribers: MutexGuard<'a, Vec<Weak<Queue>>>,
}

impl Publishing<'_> {
    /// Hands the removed objects to every subscriber, or drops them if there
    /// is none. Called once the object container's locks are released, so
    /// subscribers and destructors never hold them up.
    pub fn publish<T: ObjectComponents>(
        self,
        _token: &Token,
        removed: Vec<(ObjectIndexInObjectContainer, T)>,
    ) {
        let queues: Vec<Arc<Queue>> = self.subscribers.iter().filter_map(Weak::upgrade).collect();
        let mut wakers = Vec::new();
        if !queues.is_empty() {
            for (index, object) in removed {
                let removed_object = RemovedObject {
                    index: ObjectIndex::new(self.object_container_index, index),
                    object: Arc::new(object),
                };
                for queue in &queues {
                    wakers.extend(queue.push(removed_object.clone()));
                }
            }
        }
        // Destructors (of the objects if nobody received them, or of a queue
        // whose receiver was just dropped) and wakers run without the lock,
        // so they can subscribe.
        drop(self);
        drop(queues);
        for waker in wakers {
            waker.wake();
        }
    }
}

/// Ends the subscriptions: the `Container` is gone, nothing more will be
/// removed.
impl Drop for RemovalSubscribers {
    fn drop(&mut self) {
        for queue in self.subscribers.get_mut().iter().filter_map(Weak::upgrade) {
            queue.close();
        }
    }
}

/// The removed objects waiting for one subscriber.
pub(crate) struct Queue(Mutex<QueueState>);

#[derive(Default)]
struct QueueState {
    removed: VecDeque<RemovedObject>,
    /// The task waiting in [`RemovalReceiver::recv`].
    waker: Option<Waker>,
    /// No more objects will come.
    closed: bool,
}

impl Queue {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(QueueState::default())))
    }

    /// Returns the waker to wake.
    fn push(&self, removed: RemovedObject) -> Option<Waker> {
        let mut state = self.0.lock();
        state.removed.push_back(removed);
        state.waker.take()
    }

    pub(crate) fn close(&self) {
        let waker = {
            let mut state = self.0.lock();
            state.closed = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// Receives the objects removed from the object types a read-only view
/// descriptor covers: see
/// [`Container::subscribe_to_removals`](crate::Container::subscribe_to_removals).
///
/// The queue is unbounded: reading it is the subscriber's responsibility,
/// as the objects it holds stay alive until then. Dropping the receiver
/// ends the subscription.
pub struct RemovalReceiver {
    queue: Arc<Queue>,
}

impl std::fmt::Debug for RemovalReceiver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.queue.0.lock();
        f.debug_struct("RemovalReceiver")
            .field("received", &state.removed.len())
            .field("closed", &state.closed)
            .finish()
    }
}

impl RemovalReceiver {
    pub(crate) fn new(queue: Arc<Queue>) -> Self {
        Self { queue }
    }

    /// Takes every removed object received so far, in the order they were
    /// removed, without waiting. Iterate them by value, or by reference
    /// like a view, with [`removed_iter!`](crate::removed_iter).
    pub fn drain(&self) -> RemovedObjects {
        RemovedObjects(std::mem::take(&mut self.queue.0.lock().removed))
    }

    /// Waits for the next removed object. `None` once nothing is left to
    /// receive and nothing more can come: the `Container` is gone (every
    /// handle to it dropped), or the subscription's view descriptor covers
    /// no object type (then right away).
    ///
    /// Takes `&mut self`: one task waits on a receiver at a time. Subscribe
    /// again for another task.
    pub fn recv(&mut self) -> RemovalRecv<'_> {
        RemovalRecv { receiver: self }
    }
}

/// The removed objects taken by [`RemovalReceiver::drain`], in the order
/// they were removed.
///
/// An iterator that hands them out by value. Iterating a reference to it
/// borrows the objects it still holds instead, which
/// [`removed_iter!`](crate::removed_iter) does to read them like a view:
///
/// ```
/// # use nalfecs::Container;
/// # pub struct Position(pub f32);
/// # pub struct Velocity(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position, velocity: Velocity }
/// # let container = Container::builder().with::<Ball>().build();
/// let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
/// let removals = container.subscribe_to_removals(&positions);
/// let ball = container
///     .add_later(Ball { position: Position(1.0), velocity: Velocity(2.0) })
///     .unwrap();
/// container.remove_later(ball);
///
/// let removed = removals.drain();
/// for (index, position, velocity) in nalfecs::removed_iter!(<Position, ?Velocity>, &removed) {
///     assert_eq!(index, ball);
///     assert_eq!((position.0, velocity.map(|velocity| velocity.0)), (1.0, Some(2.0)));
/// }
/// assert_eq!(removed.len(), 1);
/// ```
#[derive(Debug, Default)]
pub struct RemovedObjects(VecDeque<RemovedObject>);

impl RemovedObjects {
    /// The objects it still holds, by reference.
    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, RemovedObject> {
        self.0.iter()
    }
}

impl Iterator for RemovedObjects {
    type Item = RemovedObject;

    fn next(&mut self) -> Option<RemovedObject> {
        self.0.pop_front()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.0.len(), Some(self.0.len()))
    }
}

impl DoubleEndedIterator for RemovedObjects {
    fn next_back(&mut self) -> Option<RemovedObject> {
        self.0.pop_back()
    }
}

impl ExactSizeIterator for RemovedObjects {}

impl std::iter::FusedIterator for RemovedObjects {}

impl<'a> IntoIterator for &'a RemovedObjects {
    type Item = &'a RemovedObject;
    type IntoIter = std::collections::vec_deque::Iter<'a, RemovedObject>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The future of [`RemovalReceiver::recv`].
#[derive(Debug)]
pub struct RemovalRecv<'a> {
    receiver: &'a mut RemovalReceiver,
}

impl Future for RemovalRecv<'_> {
    type Output = Option<RemovedObject>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.receiver.queue.0.lock();
        if let Some(removed) = state.removed.pop_front() {
            Poll::Ready(Some(removed))
        } else if state.closed {
            Poll::Ready(None)
        } else {
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object_container_index::ContainerId;

    #[test]
    fn ended_subscriptions_are_cleaned_up_when_subscribing() {
        let subscribers = RemovalSubscribers::new(ObjectContainerIndex {
            container_id: ContainerId::unique(),
            position: 0,
        });
        // An object type without removals: publishing never cleans up.
        for _ in 0..100 {
            let queue = Queue::new();
            subscribers.subscribe(&queue);
            drop(queue);
        }
        assert_eq!(subscribers.subscribers.lock().len(), 1);
    }

    /// Publishing holds off subscriptions, so a subscriber never receives a
    /// batch applied before it subscribed.
    #[test]
    fn subscribing_waits_for_the_batch_being_published() {
        let subscribers = RemovalSubscribers::new(ObjectContainerIndex {
            container_id: ContainerId::unique(),
            position: 0,
        });
        let first = Queue::new();
        subscribers.subscribe(&first);
        let late = Queue::new();

        let publishing = subscribers
            .start_publishing(&Token::new(), true)
            .expect("there is a subscriber");
        std::thread::scope(|scope| {
            let subscribing = scope.spawn(|| subscribers.subscribe(&late));
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!subscribing.is_finished(), "subscribing waits");
            publishing.publish(
                &Token::new(),
                vec![(
                    ObjectIndexInObjectContainer {
                        slot: 0,
                        version: 0,
                    },
                    Item,
                )],
            );
        });

        assert_eq!(first.0.lock().removed.len(), 1);
        assert!(late.0.lock().removed.is_empty());
    }

    struct Item;

    impl ObjectComponents for Item {
        fn component(&self, _: TypeId) -> Option<&dyn Any> {
            None
        }
    }
}
