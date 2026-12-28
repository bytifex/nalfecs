use std::sync::{Arc, Weak};

use parking_lot::Mutex;

use crate::{
    dyn_vec::DynVec,
    pending::{PendingOperation, PendingQueue},
};

/// Stands for one task or thread in the calls of a [`Container`](crate::Container), so that the
/// compiler can tell what the task may do.
///
/// Create one per task or thread, keep it for as long as that lives, and pass it to
/// everything that the task calls. A guard keeps the memory of what was queued through it; a
/// guard that is new for every use allocates it again.
///
/// - **Reading needs a [`Session`](crate::Session),** which
///   [`Container::enter_blocking`](crate::Container::enter_blocking) starts with everything that
///   the task reads in it. The session borrows the guard by `&mut` until it ends, so a guard has
///   one session at a time.
/// - **The calls that write at once take the guard by `&mut`** as well, e.g. `add_blocking` and
///   `apply_pending_blocking`. They wait for the sessions that read what they write, so they can't
///   be called during a session of the guard.
/// - **Queued operations keep their order.** What is queued through a guard and its sessions
///   is applied in the order it was queued.
/// - **Queued operations wait in the guard,** so that tasks that queue at the same time don't wait
///   for each other. They reach the queue of their container when the guard hands them over: when a
///   session of the guard starts or ends, when
///   [`apply_pending_blocking`](crate::Container::apply_pending_blocking) is called through the
///   guard, when [`hand_over`](Self::hand_over) is called, and when the guard is dropped. Until
///   then no other task's `apply_pending_blocking` applies them. Between two guards, the order is
///   the one in which their operations reach the queue.
///
/// A guard is not bound to a container.
///
/// ```
/// # use nalfecs::{Container, TaskGuard, component_types};
/// # pub struct Position(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position }
/// # let container = Container::builder().with_container_of::<Ball>().build();
/// let mut guard = TaskGuard::new();
/// let ball = container.add_blocking(&mut guard, Ball { position: Position(0.0) }).unwrap();
///
/// let descriptor = container.view_descriptor(component_types!(Position));
/// {
///     let session = container.enter_blocking(&mut guard, &descriptor);
///     // Waits in the guard until the session ends.
///     session.remove_later(ball);
///     assert_eq!(session.views().len(), 1);
/// }
/// assert!(container.enter_blocking(&mut guard, &descriptor).views().is_empty());
/// ```
///
/// # One guard per task
///
/// Nothing can check that a task has one guard, and a task with two can wait for itself
/// forever:
///
/// - It has a session through one guard, and makes a call that writes at once, e.g.
///   `add_blocking`, through the other one.
/// - It has a session through one guard, and enters a second session of the same container through
///   the other one, while a call of another task that writes at once waits for the first session.
///   A session waits behind a waiting writer, so that writers are not kept out forever.
///
/// A session belongs to one container, so a task that reads two containers at the same time
/// needs a guard and a session for each. Such tasks must enter the containers in the same
/// order everywhere: two tasks that enter them in opposite orders can wait for each other
/// forever, while calls that write at once wait on both containers.
///
/// # Sessions across an `.await`
///
/// A session and its views can be held across an `.await`, also in a task that changes its thread.
/// The calls whose names end in `_blocking` block the thread while they wait, though. So while a
/// session may be held across an `.await`, no task or thread may make a call that writes at once:
/// with every thread of the runtime blocked, the task that holds the session could not go on.
/// `add_later` and the other queueing calls never wait.
pub struct TaskGuard {
    /// What was queued and is not handed over yet, per queue. A buffer stays here, empty,
    /// after its operations are handed over, so that it has memory for the next ones.
    ///
    /// Only the threads that share the guard wait for this lock. Without the buffers, the
    /// threads that queue at the same time waited for the lock of the container's queue: 8
    /// threads took 20 to 130 times as long per operation as 1 (rustc 1.100.1).
    buffers: Mutex<Vec<Buffer>>,
}

/// The operations queued for one queue, in the order they were queued.
struct Buffer {
    /// Weak, so that a guard that once queued for a container doesn't keep its queue alive.
    queue: Weak<PendingQueue>,
    operations: DynVec<dyn PendingOperation>,
}

impl TaskGuard {
    /// Creates a guard without a session. It allocates nothing.
    pub const fn new() -> Self {
        Self {
            buffers: Mutex::new(Vec::new()),
        }
    }

    /// Hands the operations that the guard keeps over to the queues of their containers, in
    /// the order they were queued.
    ///
    /// The guard does that by itself when one of its sessions starts or ends, when
    /// `apply_pending_blocking` is called through it, and when it is dropped. A task that only
    /// queues, and keeps its guard, calls this when other tasks may apply what it queued.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types};
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ball { position: Position }
    /// # let container = Container::builder().with_container_of::<Ball>().build();
    /// # let mut main = TaskGuard::new();
    /// # let ball = container.add_blocking(&mut main, Ball { position: Position(0.0) }).unwrap();
    /// # let descriptor = container.view_descriptor(component_types!(Position));
    /// let mut worker = TaskGuard::new();
    /// container.remove_later(&worker, ball);
    ///
    /// // The removal is still with the worker's guard.
    /// container.apply_pending_blocking(&mut main);
    /// assert_eq!(container.enter_blocking(&mut main, &descriptor).views().len(), 1);
    ///
    /// worker.hand_over();
    /// container.apply_pending_blocking(&mut main);
    /// assert!(container.enter_blocking(&mut main, &descriptor).views().is_empty());
    /// ```
    pub fn hand_over(&mut self) {
        self.hand_over_all(None, |_operations| {});
    }

    /// What the guard keeps for `queue`, if it keeps anything: for the caller to hand over.
    // Marked `#[inline]` because it is not generic: without the mark it may stay a call from
    // code that is built in another crate.
    #[inline]
    pub(crate) fn queued_for(
        &mut self,
        queue: &Arc<PendingQueue>,
    ) -> Option<&mut DynVec<dyn PendingOperation>> {
        // No other thread has the guard, so the lock is not taken.
        self.buffers
            .get_mut()
            .iter_mut()
            .find(|buffer| {
                !buffer.operations.is_empty()
                    && std::ptr::eq(buffer.queue.as_ptr(), Arc::as_ptr(queue))
            })
            .map(|buffer| &mut buffer.operations)
    }

    /// Ends the session of the container that `queue` belongs to: `take_over` gets what the
    /// guard keeps for it, if anything, and moves it to the queue.
    pub(crate) fn end_session(
        &mut self,
        queue: &Arc<PendingQueue>,
        take_over: impl FnMut(&mut DynVec<dyn PendingOperation>),
    ) {
        self.hand_over_all(Some(queue), take_over);
    }

    /// Keeps `operation` for `queue` until the guard hands it over.
    pub(crate) fn buffer<O: PendingOperation + 'static>(
        &self,
        queue: &Arc<PendingQueue>,
        operation: O,
    ) {
        let mut buffers = self.buffers.lock();
        let position = buffers
            .iter()
            .position(|buffer| std::ptr::eq(buffer.queue.as_ptr(), Arc::as_ptr(queue)));
        let buffer = match position {
            Some(position) => &mut buffers[position],
            None => {
                buffers.push(Buffer {
                    queue: Arc::downgrade(queue),
                    operations: DynVec::new(),
                });
                buffers.last_mut().expect("a buffer was pushed")
            }
        };
        buffer.operations.push(operation, |operation| operation);
    }

    /// Moves what the guard keeps into the queues it is for, and forgets the queues whose
    /// containers are gone.
    ///
    /// `alive` is a queue that needs no look at whether it is alive, if the caller has one.
    /// What the guard keeps for it goes to `take_over_alive`.
    fn hand_over_all(
        &mut self,
        alive: Option<&Arc<PendingQueue>>,
        mut take_over_alive: impl FnMut(&mut DynVec<dyn PendingOperation>),
    ) {
        // No other thread has the guard, so the lock is not taken.
        self.buffers.get_mut().retain_mut(|buffer| {
            if buffer.operations.is_empty() {
                return buffer.queue.strong_count() > 0;
            }

            if let Some(alive) = alive
                && std::ptr::eq(buffer.queue.as_ptr(), Arc::as_ptr(alive))
            {
                take_over_alive(&mut buffer.operations);
                return true;
            }

            // Operations for another queue: queued outside a session, or in one that was
            // leaked.
            match buffer.queue.upgrade() {
                Some(queue) => {
                    queue.take_over(&mut buffer.operations);
                    true
                }
                None => false,
            }
        });
    }
}

impl Default for TaskGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.hand_over();
    }
}
