use std::sync::{Arc, Weak};

use parking_lot::Mutex;

use crate::{
    dyn_vec::DynVec,
    pending::{PendingOperation, PendingQueue},
};

/// Stands for one task or thread in the calls of a [`Container`](crate::Container), so that the
/// compiler can tell what the task may do.
///
/// Create one per task or thread, and pass it to everything that the task calls:
///
/// - **Reading needs a [`Session`](crate::Session),** which
///   [`Container::enter`](crate::Container::enter) starts with everything that the task reads
///   in it. The session borrows the guard by `&mut` until it ends, so a guard has one session
///   at a time.
/// - **`try_add` and `apply_pending` take the guard by `&mut`** as well, since they wait for
///   the sessions that read what they write: they can't be called during a session of the
///   guard.
/// - **Queued operations keep their order.** What is queued through a guard and its sessions
///   is applied in the order it was queued. What is queued in a session waits in the guard,
///   and reaches the queue of the container when the session ends. Other guards queue
///   independently: between two guards, the order is the one in which their operations reach
///   the queue.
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
/// let ball = container.try_add(&mut guard, Ball { position: Position(0.0) }).unwrap();
///
/// let descriptor = container.view_descriptor(component_types!(Position));
/// {
///     let session = container.enter(&mut guard, &descriptor);
///     // Waits in the guard until the session ends.
///     session.remove_later(ball);
///     assert_eq!(session.views().len(), 1);
/// }
/// assert!(container.enter(&mut guard, &descriptor).views().is_empty());
/// ```
///
/// # One guard per task
///
/// Nothing can check that a task has one guard, and a task with two can wait for itself
/// forever:
///
/// - It has a session through one guard, and calls `try_add` or `apply_pending` through the
///   other one.
/// - It has a session through one guard, and enters a second session of the same container
///   through the other one, while a `try_add` or `apply_pending` of another task waits for
///   the first session. A session waits behind a waiting writer, so that writers are not
///   kept out forever.
///
/// A session belongs to one container, so a task that reads two containers at the same time
/// needs a guard and a session for each. Such tasks must enter the containers in the same
/// order everywhere: two tasks that enter them in opposite orders can wait for each other
/// forever, while `try_add` or `apply_pending` wait on both containers.
///
/// # Sessions across an `.await`
///
/// A session and its views can be held across an `.await`, also in a task that changes its
/// thread. `enter`, `try_add` and `apply_pending` block the thread while they wait, though.
/// So while a session may be held across an `.await`, no task or thread may call `try_add`
/// or `apply_pending`: with every thread of the runtime blocked, the task that holds the
/// session could not go on. `try_add_later` and the other queueing calls never wait.
pub struct TaskGuard {
    /// What was queued in a session, per queue. A buffer stays here, empty, after its
    /// operations are handed over, so that it has memory for the next ones.
    ///
    /// Only the threads that share the guard's session wait for this lock. Without the
    /// buffers, the threads that queue at the same time waited for the lock of the
    /// container's queue: 4 threads took 10 to 20 times as long per operation as 1
    /// (rustc 1.100.1).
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

    /// Ends the session of the container that `queue` belongs to: `take_over` gets what was
    /// queued in it, if anything was, and moves it to the queue.
    pub(crate) fn end_session(
        &mut self,
        queue: &Arc<PendingQueue>,
        take_over: impl FnMut(&mut DynVec<dyn PendingOperation>),
    ) {
        self.hand_over(Some(queue), take_over);
    }

    /// Keeps `operation` for `queue` until the guard's session ends.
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
    fn hand_over(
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

            // Only a session that was leaked left operations for another queue.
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
        // Only what was queued in a session that was leaked is still here.
        self.hand_over(None, |_operations| {});
    }
}
