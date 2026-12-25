use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use bytifex_utils::containers::sbo_vec::SboVec;
use parking_lot::Mutex;

use crate::{
    apply_scope,
    dyn_vec::DynVec,
    pending::{PendingOperation, PendingQueue},
};

/// What one task or thread holds of nalfecs' locks, and what it queued while it held them.
///
/// Every call that takes a view or queues an operation gets a guard. Create one per task or
/// thread, and pass it to everything that the task calls:
///
/// - **Views are counted.** The first view of a guard waits for a thread that is waiting to
///   write ([`Container::try_add`](crate::Container::try_add),
///   [`Container::apply_pending`](crate::Container::apply_pending)); a view that is taken
///   while the guard has one does not, so that it can't wait for a writer that waits for the
///   other view.
/// - **Queued operations keep their order.** What is queued through a guard is applied in the
///   order it was queued. While the guard has a view, the operations wait in the guard, and
///   reach the queues of their containers when its last view ends. Other guards queue
///   independently: between two guards, the order is the one in which their operations
///   reach the queue.
/// - **`try_add` and `apply_pending` take the guard by `&mut`,** since they wait for the views
///   to end: they can't be called while a view of the guard exists.
///
/// A guard is not bound to a container.
///
/// ```
/// # use nalfecs::{Container, Guard, component_types};
/// # pub struct Position(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { position: Position }
/// # let container = Container::builder().with_container_of::<Ball>().build();
/// let mut guard = Guard::new();
/// let ball = container.try_add(&mut guard, Ball { position: Position(0.0) }).unwrap();
///
/// let descriptor = container.view_descriptor(component_types!(Position));
/// {
///     let view = container.view(&guard, &descriptor);
///     // Waits in the guard until the view ends.
///     container.remove_later(&guard, ball);
///     assert_eq!(view.len(), 1);
/// }
/// assert!(container.view(&guard, &descriptor).is_empty());
/// ```
///
/// # One guard per task
///
/// A task that takes a view through one guard and calls `try_add` or `apply_pending` through
/// another one waits for itself forever. Nothing can check this.
///
/// # Views across an `.await`
///
/// A view can be held across an `.await`, also in a task that changes its thread. `view`,
/// `view_on`, `try_add` and `apply_pending` block the thread while they wait, though. So while
/// a view may be held across an `.await`, no task or thread may call `try_add` or
/// `apply_pending`: with every thread of the runtime blocked, the task that holds the view
/// could not go on. `try_add_later` and the other queueing calls never wait.
pub struct Guard {
    held_views: AtomicUsize,
    /// False only if no buffer holds an operation. It spares a view that queued nothing the
    /// lock of `buffers` when it ends. Changed only with `buffers` locked.
    has_buffered: AtomicBool,
    /// What was queued while the guard had a view, per queue. A buffer stays here, empty,
    /// after its operations are handed over, so that it keeps its memory.
    ///
    /// Nobody waits for this lock, unless threads share the guard. Without it, the threads
    /// that queue at the same time waited for the lock of the container's queue: 4 threads
    /// took 10 to 20 times as long per operation as 1 (rustc 1.100.1).
    buffers: Mutex<Vec<Buffer>>,
}

/// The operations queued for one queue, in the order they were queued.
struct Buffer {
    /// Weak, so that a guard that once queued for a container doesn't keep its queue alive.
    queue: Weak<PendingQueue>,
    operations: DynVec<dyn PendingOperation>,
}

impl Guard {
    /// Creates a guard without a view. It allocates nothing.
    pub const fn new() -> Self {
        Self {
            held_views: AtomicUsize::new(0),
            has_buffered: AtomicBool::new(false),
            buffers: Mutex::new(Vec::new()),
        }
    }

    /// The number of views that exist of the guard.
    pub(crate) fn held_views(&self) -> usize {
        self.held_views.load(Ordering::SeqCst)
    }

    /// Panics if a view of the guard exists. `misuse` says what can't be done then.
    ///
    /// The callers have the guard by `&mut`, so only a view that was leaked gets here.
    #[track_caller]
    pub(crate) fn assert_has_no_view(&self, misuse: &str) {
        assert!(
            self.held_views() == 0,
            "{misuse} while a view of the guard exists; a view that is leaked with \
             `mem::forget` counts forever"
        );
    }

    /// Counts a view of the container that `viewed` is the queue of.
    ///
    /// # Panics
    ///
    /// If the current thread is applying queued operations.
    #[track_caller]
    pub(crate) fn enter_view<'a>(&'a self, viewed: &'a Arc<PendingQueue>) -> HeldView<'a> {
        apply_scope::assert_not_applying(
            "a view can't be taken",
            "e.g. in the `Drop` of a removed component",
        );

        HeldView {
            guard: self,
            viewed,
            is_outermost: self.held_views.fetch_add(1, Ordering::SeqCst) == 0,
        }
    }

    /// Keeps `operation` for `queue` until the guard's last view ends. Without a view it
    /// gives `operation` back.
    pub(crate) fn buffer<O: PendingOperation + 'static>(
        &self,
        queue: &Arc<PendingQueue>,
        operation: O,
    ) -> Result<(), O> {
        // The usual case of a guard without a view needs no lock.
        if self.held_views() == 0 {
            return Err(operation);
        }

        let mut buffers = self.buffers.lock();
        // The end of the last view lowers the count and then reads this mark; here the mark
        // is set and then the count is read. So that end sees the mark, or this sees that no
        // view is left, and no operation stays behind in a buffer.
        if !self.has_buffered.load(Ordering::SeqCst) {
            self.has_buffered.store(true, Ordering::SeqCst);
        }
        if self.held_views() == 0 {
            return Err(operation);
        }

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

        Ok(())
    }

    /// Moves what the guard keeps into the queues it is for.
    ///
    /// `alive` is a queue that needs no look at whether it is alive, if the caller has one.
    pub(crate) fn hand_over(&self, alive: Option<&Arc<PendingQueue>>) {
        if !self.has_buffered.load(Ordering::SeqCst) {
            return;
        }

        // What may run code of the user when it is dropped: a queue whose container is gone
        // drops its operations. Dropped below, with the buffers unlocked, so that such code
        // can queue through this guard.
        let mut queues = SboVec::<Arc<PendingQueue>, 2>::new();
        let mut orphaned = SboVec::<DynVec<dyn PendingOperation>, 1>::new();

        let mut buffers = self.buffers.lock();
        self.has_buffered.store(false, Ordering::SeqCst);
        buffers.retain_mut(|buffer| {
            if buffer.operations.is_empty() {
                return buffer.queue.strong_count() > 0;
            }

            if let Some(alive) = alive
                && std::ptr::eq(buffer.queue.as_ptr(), Arc::as_ptr(alive))
            {
                alive.take_over(&mut buffer.operations);
                return true;
            }

            match buffer.queue.upgrade() {
                Some(queue) => {
                    queue.take_over(&mut buffer.operations);
                    queues.push(queue);
                    true
                }
                None => {
                    orphaned.push(std::mem::take(&mut buffer.operations));
                    false
                }
            }
        });
        drop(buffers);
    }
}

impl Default for Guard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Only what was queued under a leaked view is still here.
        self.hand_over(None);
    }
}

/// Counts one view among those of its guard, for as long as it exists.
pub(crate) struct HeldView<'a> {
    guard: &'a Guard,
    /// The queue of the view's container.
    viewed: &'a Arc<PendingQueue>,
    is_outermost: bool,
}

impl HeldView<'_> {
    /// Whether the guard had no view when this one was counted.
    pub(crate) fn is_outermost(&self) -> bool {
        self.is_outermost
    }
}

impl Drop for HeldView<'_> {
    fn drop(&mut self) {
        if self.guard.held_views.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.guard.hand_over(Some(self.viewed));
        }
    }
}
