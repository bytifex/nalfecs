//! Ending a `Container::deferred_async` scope while the locks are busy.
//!
//! Retrying in a loop would keep a core busy and could be starved by views
//! that keep overlapping, because a failed try never waits in line. Instead,
//! a helper thread does the blocking flush (waiting in line, like
//! `Container::deferred`) while the task sleeps until it is woken.
//!
//! The helper thread only runs while tasks are waiting. Tasks that start
//! waiting during a flush are served together by the next one.

use std::{
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

use parking_lot::Mutex;

use crate::Container;

/// The helper thread of a `Container` and the tasks waiting for it.
#[derive(Default)]
pub(crate) struct FlushThread {
    state: Mutex<FlushThreadState>,
}

#[derive(Default)]
struct FlushThreadState {
    running: bool,
    /// Tasks whose operations are queued, waiting for the next flush.
    waiters: Vec<Arc<Mutex<Waiter>>>,
}

/// Shared between a waiting task and the helper thread.
#[derive(Default)]
struct Waiter {
    result: Option<FlushResult>,
    waker: Option<Waker>,
}

#[derive(Clone, Copy)]
enum FlushResult {
    Applied,
    /// The destructor of a removed component panicked.
    Panicked,
}

impl FlushThread {
    /// Applies every operation queued so far on the helper thread, starting
    /// it if needed. The returned future completes when they are applied.
    pub(crate) fn flush(&self, container: &Container) -> FlushDone {
        let waiter = Arc::new(Mutex::new(Waiter::default()));

        let mut state = self.state.lock();
        state.waiters.push(waiter.clone());
        if !state.running {
            let container = container.clone();
            std::thread::Builder::new()
                .name("nalfecs-flush".to_owned())
                .spawn(move || run(&container))
                .expect("nalfecs: failed to spawn the thread ending `deferred_async` scopes");
            // Only once it exists: if spawning fails, the next request tries
            // again instead of waiting for a thread that never started.
            state.running = true;
        }

        FlushDone { waiter }
    }
}

/// The helper thread: flushes until no task is waiting.
fn run(container: &Container) {
    let state = &container.flush_thread().state;
    loop {
        // These tasks queued their operations before this flush starts, so it
        // applies them.
        let waiters = {
            let mut state = state.lock();
            if state.waiters.is_empty() {
                state.running = false;
                return;
            }
            std::mem::take(&mut state.waiters)
        };

        let result = match catch_unwind(AssertUnwindSafe(|| container.apply_pending())) {
            Ok(()) => FlushResult::Applied,
            Err(_) => FlushResult::Panicked,
        };

        for waiter in waiters {
            let mut waiter = waiter.lock();
            waiter.result = Some(result);
            if let Some(waker) = waiter.waker.take() {
                waker.wake();
            }
        }
    }
}

/// Completes when the helper thread has applied the operations. Dropping it
/// cancels nothing: they are applied anyway.
pub(crate) struct FlushDone {
    waiter: Arc<Mutex<Waiter>>,
}

impl Future for FlushDone {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut waiter = self.waiter.lock();
        match waiter.result {
            Some(FlushResult::Applied) => Poll::Ready(()),
            Some(FlushResult::Panicked) => panic!(
                "nalfecs: applying the operations of a `Container::deferred_async` scope panicked"
            ),
            None => {
                waiter.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}
