//! Ending a `Container::deferred_async` scope when the component locks are
//! busy.
//!
//! Retrying `try_flush` in a loop would keep a core busy for as long as
//! another thread holds a view, and could be starved forever by views that
//! keep overlapping, because a failed try never waits in line. Instead, the
//! blocking flush runs on a helper thread, which waits in line for the locks
//! like `Container::deferred` does, while the task sleeps until it is woken.
//!
//! The helper thread only exists while flushes are requested. Requests that
//! arrive while it is flushing are served together by its next flush, so a
//! burst of contended scopes costs one thread and few flushes.

use std::{
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

use parking_lot::Mutex;

use crate::Container;

#[derive(Default)]
pub(crate) struct AsyncFlusher {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Incremented by every request; a flush serves the requests made before
    /// it started.
    requested: u64,
    worker_running: bool,
    waiters: Vec<Waiter>,
}

struct Waiter {
    request: u64,
    slot: Arc<Mutex<WaitSlot>>,
}

#[derive(Default)]
struct WaitSlot {
    outcome: Option<Outcome>,
    waker: Option<Waker>,
}

#[derive(Clone, Copy)]
enum Outcome {
    Applied,
    Panicked,
}

impl AsyncFlusher {
    /// Has every operation queued so far applied by a blocking flush on the
    /// helper thread. The returned future completes when it is done.
    pub(crate) fn request(&self, container: &Container) -> FlushDone {
        let slot = Arc::new(Mutex::new(WaitSlot::default()));

        let mut state = self.state.lock();
        state.requested += 1;
        let request = state.requested;
        state.waiters.push(Waiter {
            request,
            slot: slot.clone(),
        });

        if !state.worker_running {
            state.worker_running = true;
            let container = container.clone();
            std::thread::Builder::new()
                .name("nalfecs-flush".to_owned())
                .spawn(move || run_worker(&container))
                .expect("nalfecs: failed to spawn the thread ending `deferred_async` scopes");
        }

        FlushDone { slot }
    }
}

fn run_worker(container: &Container) {
    let flusher = container.async_flusher();
    loop {
        let served_up_to = {
            let mut state = flusher.state.lock();
            if state.waiters.is_empty() {
                state.worker_running = false;
                return;
            }
            state.requested
        };

        // Every request up to `served_up_to` was made after its operations
        // were queued, so this flush applies them.
        let outcome = match catch_unwind(AssertUnwindSafe(|| container.apply_pending_blocking())) {
            Ok(()) => Outcome::Applied,
            // A destructor of a removed component panicked. The panic is
            // reported to the waiting tasks.
            Err(_) => Outcome::Panicked,
        };

        let served: Vec<Waiter> = {
            let mut state = flusher.state.lock();
            let (served, waiting) = std::mem::take(&mut state.waiters)
                .into_iter()
                .partition(|waiter| waiter.request <= served_up_to);
            state.waiters = waiting;
            served
        };

        for waiter in served {
            let mut slot = waiter.slot.lock();
            slot.outcome = Some(outcome);
            if let Some(waker) = slot.waker.take() {
                waker.wake();
            }
        }
    }
}

/// Completes when the helper thread has applied the requested operations.
/// Dropping it does not cancel anything: the operations are applied anyway.
pub(crate) struct FlushDone {
    slot: Arc<Mutex<WaitSlot>>,
}

impl Future for FlushDone {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut slot = self.slot.lock();
        match slot.outcome {
            Some(Outcome::Applied) => Poll::Ready(()),
            Some(Outcome::Panicked) => panic!(
                "nalfecs: applying the operations of a `Container::deferred_async` scope panicked"
            ),
            None => {
                match &mut slot.waker {
                    Some(waker) => waker.clone_from(cx.waker()),
                    None => slot.waker = Some(cx.waker().clone()),
                }
                Poll::Pending
            }
        }
    }
}
