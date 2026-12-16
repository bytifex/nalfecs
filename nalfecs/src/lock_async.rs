//! Locking views in async code without blocking the thread:
//! [`Container::lock_view_async`].
//!
//! The future tries every lock, like `Container::try_lock_view`. If one is
//! held, it registers its waker with the container's [`Waiters`] and tries
//! once more; the holder wakes it when it releases its locks.
//!
//! No wake-up is lost: the waiter registers, then a `SeqCst` fence, then
//! tries the locks; a releaser releases its locks, then a `SeqCst` fence,
//! then checks for waiters. Of two fences, one comes first, so either the
//! waiter's try sees the released lock, or the releaser sees the waiter.
//!
//! Only releases of locks that were held for a view or for applying
//! operations wake the waiters: views when they are dropped, and applying
//! when it is done. A try that fails halfway releases the locks it took
//! without waking anyone, so two waiting tasks cannot keep waking each other
//! while a third holds a lock they both need. That is safe because tries are
//! serialized ([`Tries`]): no other try can see the locks a failing one holds
//! for a moment, so whatever makes a try fail is held by a view, by applying,
//! or by a thread waiting for its view or for applying, and those wake the
//! waiters once they release it. Without that, a waiter could fail on a lock
//! that a failing try holds after the view it failed on was dropped: nobody
//! would wake it. Locking that panics halfway wakes them
//! ([`NotifyIfUnwinding`]), and so does applying whose destructors panic.

use std::{
    cell::{Cell, OnceCell, RefCell},
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering, fence},
    task::{Context, Poll, Waker},
};

use parking_lot::{Mutex, MutexGuard};

use crate::{
    __private::LockMode,
    Container, ViewDescriptors,
    deadlock::{Deadlock, Holder, Need, Owner, TASK_DEADLOCK, merge},
    inline_vec::InlineVec,
};

/// The queues of operations a task waits for before it locks its views
/// (see `Container::apply_queues`): for each object type, how many batches
/// had been applied when it started waiting. Once that count moves on, the
/// task no longer waits for the queue: it waited for the batch it found.
#[derive(Default)]
pub struct Deferral(RefCell<InlineVec<(usize, u64), 4>>);

impl Deferral {
    /// Whether the task waited for the queue at `position`, and batches
    /// were applied since: `applied` now.
    pub(crate) fn waited_through(&self, position: usize, applied: u64) -> bool {
        self.0
            .borrow()
            .iter()
            .any(|&(waited, seen)| waited == position && applied > seen)
    }

    /// Records that the task waits for the queue at `position`, when
    /// `applied` batches had been applied, unless it already does.
    pub(crate) fn wait_for(&self, position: usize, applied: u64) {
        let mut waits = self.0.borrow_mut();
        if !waits.iter().any(|&(waited, _)| waited == position) {
            waits.push((position, applied));
        }
    }

    /// The object types whose queues it waits for.
    fn positions(&self) -> InlineVec<usize, 4> {
        self.0
            .borrow()
            .iter()
            .map(|&(position, _)| position)
            .collect()
    }
}

/// A task locking views: whose locks they are, for the deadlock detection,
/// and the queues it waits for.
pub struct Task<'a> {
    pub(crate) holder: Option<Holder>,
    pub(crate) deferral: &'a Deferral,
}

/// The tasks waiting in [`Container::lock_view_async`] for a lock to be
/// released, one list per `Container`.
#[derive(Default)]
pub(crate) struct Waiters {
    /// Serializes the tries, see the module documentation.
    pub(crate) tries: Tries,
    wakers: Mutex<Vec<Waker>>,
    /// Whether `wakers` is not empty, so releasing costs no lock without
    /// waiters. Changed under the lock of `wakers`.
    waiting: AtomicBool,
}

impl Waiters {
    /// Registers `waker`, to be woken when a view or an apply releases its
    /// locks. The caller must try the locks again afterwards (see the
    /// module documentation).
    fn register(&self, waker: &Waker) {
        {
            let mut wakers = self.wakers.lock();
            if !wakers.iter().any(|registered| registered.will_wake(waker)) {
                wakers.push(waker.clone());
            }
            self.waiting.store(true, Ordering::Relaxed);
        }
        fence(Ordering::SeqCst);
    }

    /// Wakes every waiting task. Called once locks are released.
    #[inline]
    pub(crate) fn notify(&self) {
        fence(Ordering::SeqCst);
        if self.waiting.load(Ordering::Relaxed) {
            self.wake_all();
        }
    }

    #[cold]
    fn wake_all(&self) {
        let wakers = {
            let mut wakers = self.wakers.lock();
            self.waiting.store(false, Ordering::Relaxed);
            std::mem::take(&mut *wakers)
        };
        // Without the lock: a woken task may run right away, and register
        // again.
        for waker in wakers {
            waker.wake();
        }
    }
}

/// Serializes the tries of a `Container` to take locks without waiting
/// (`Container::try_lock_view`, `Container::lock_view_async`, and applying
/// operations without waiting): a try holds it from before its first lock
/// until it has released them all, if it fails, so that no other try sees
/// them (see the module documentation). Only held while locks are tried,
/// never while waiting for one or running the code of a user, so it is
/// held briefly.
#[doc(hidden)]
#[derive(Default)]
pub struct Tries(Mutex<()>);

impl Tries {
    /// Held until the locks a try took are released, if `mode` is
    /// [`LockMode::Try`]; waiting cannot fail halfway, so it needs none.
    #[inline]
    #[track_caller]
    pub fn serialize(&self, mode: LockMode<'_>) -> Option<MutexGuard<'_, ()>> {
        if mode.is_try() {
            crate::lock_tracking::assert_not_applying("trying locks");
        }
        mode.is_try().then(|| self.0.lock())
    }
}

/// Wakes the waiters of a `Container` when it is dropped: the last field of
/// a view, so that it is dropped after the view's lock guards.
pub(crate) struct NotifyOnDrop<'a>(pub(crate) &'a Waiters);

impl Drop for NotifyOnDrop<'_> {
    #[inline]
    fn drop(&mut self) {
        self.0.notify();
    }
}

/// Wakes the waiters of a `Container` if locking views panics (when views
/// locked together conflict): the locks taken so far are released by then,
/// and no view or apply will wake the tasks that failed on them. Make it
/// before taking any lock, so that it is dropped after them.
pub(crate) struct NotifyIfUnwinding<'a>(pub(crate) &'a Waiters);

impl Drop for NotifyIfUnwinding<'_> {
    #[inline]
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.notify();
        }
    }
}

/// The future of [`Container::lock_view_async`]: the view, or the views,
/// once every lock they need is free.
#[must_use = "futures do nothing unless awaited"]
pub struct LockView<'c, D> {
    container: &'c Container,
    view_descs: D,
    /// Every lock the views take, once worked out.
    needs: OnceCell<Vec<Need>>,
    /// Its wait in the deadlock detection's graph, while it waits.
    waiting: Cell<Option<u64>>,
    /// The queues it waits for.
    deferral: Deferral,
}

impl<'c, D> LockView<'c, D> {
    pub(crate) fn new(container: &'c Container, view_descs: D) -> Self {
        Self {
            container,
            view_descs,
            needs: OnceCell::new(),
            waiting: Cell::new(None),
            deferral: Deferral::default(),
        }
    }
}

impl<D> Drop for LockView<'_, D> {
    fn drop(&mut self) {
        if let Some(waiting) = self.waiting.take() {
            self.container.wait_graph().forget_waiting(waiting);
        }
    }
}

impl<D> std::fmt::Debug for LockView<'_, D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LockView")
            .field("container", self.container)
            .finish_non_exhaustive()
    }
}

impl<'c, D: ViewDescriptors> Future for LockView<'c, D> {
    type Output = D::Views<'c>;

    #[track_caller]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<D::Views<'c>> {
        let container: &'c Container = self.container;
        // The task's views are recorded as its own, for the deadlock
        // detection, unless the task cannot be told apart from others.
        let owner = Owner::task(cx.waker());
        let lock = || {
            let task = Task {
                holder: owner.clone().map(|owner| Holder {
                    owner,
                    waited: self.waiting.get(),
                }),
                deferral: &self.deferral,
            };
            let views = self
                .view_descs
                .lock(container, LockMode::Try, Some(&task))?;
            // Forgotten from the graph as the views were recorded.
            self.waiting.set(None);
            Some(views)
        };

        if let Some(views) = lock() {
            return Poll::Ready(views);
        }
        container.waiters().register(cx.waker());
        if let Some(owner) = owner.clone() {
            let mut needs = self
                .needs
                .get_or_init(|| self.view_descs.needs(container))
                .clone();
            // Waiting for a queue to be applied is waiting to write every
            // lock of its object type.
            for position in self.deferral.positions().iter() {
                needs.extend(container.apply_needs(*position));
            }
            let graph = container.wait_graph();
            match graph.wait(self.waiting.take(), owner, merge(needs)) {
                Ok(waiting) => self.waiting.set(Some(waiting)),
                Err(Deadlock) => panic!("{TASK_DEADLOCK}"),
            }
        }
        match lock() {
            Some(views) => Poll::Ready(views),
            None => Poll::Pending,
        }
    }
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::cell::RefCell;

    thread_local! {
        static FAILED_HALFWAY: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    }

    /// Called when a try fails on a component lock, still holding the
    /// locks it took before.
    pub(crate) fn failed_halfway() {
        FAILED_HALFWAY.with(|hook| {
            if let Some(hook) = &*hook.borrow() {
                hook();
            }
        });
    }

    pub(crate) fn on_failed_halfway(hook: impl Fn() + 'static) {
        FAILED_HALFWAY.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        sync::{Arc, mpsc},
        task::{Context, Poll, Wake, Waker},
        time::Duration,
    };

    use super::{AtomicBool, Ordering, test_hooks};
    use crate::{Container, ObjectContainer, type_descriptors};

    pub struct A;
    pub struct B;

    #[nalfecs::object(container_name = "PairContainer")]
    pub struct Pair {
        a: A,
        b: B,
    }

    #[derive(Default)]
    struct Woken(AtomicBool);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// A try that fails halfway holds the locks it took for a moment, after
    /// the view it failed on may have been dropped already. A task that
    /// fails on those locks then must still be woken once they are free.
    /// A try that fails halfway holds the locks it took for a moment. A task
    /// whose own try fails on them would never be woken: nobody holding a
    /// view or applying operations releases them. Tries are serialized, so
    /// that cannot happen.
    #[test]
    fn a_try_failing_halfway_does_not_strand_a_waiting_task() {
        let container =
            Container::new([Box::new(PairContainer::new()) as Box<dyn ObjectContainer>]);
        container.add_later(Pair { a: A, b: B }).unwrap();
        container.apply_pending();
        let both = container.view_descriptor(type_descriptors!(<A, B>));
        let a = container.view_descriptor(type_descriptors!(<A>));
        let b = container.view_descriptor(type_descriptors!(<B>));
        let writing_b = container.view_descriptor(type_descriptors!(<mut B>));

        let (halfway_tx, halfway_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let release_rx = release_rx;
                container.write(&writing_b, |_| release_rx.recv().unwrap());
            });
            while container.try_lock_view(&b).is_ok() {
                std::thread::yield_now();
            }
            let trying = scope.spawn(|| {
                test_hooks::on_failed_halfway(move || {
                    // Holding `A`, failed on `B`.
                    halfway_tx.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                });
                assert!(container.try_lock_view(&both).is_err());
            });
            halfway_rx.recv().unwrap();
            // Wakes nobody: no task waits yet.
            release_tx.send(()).unwrap();
            writer.join().unwrap();
            // The task's lock has to apply this first, which takes `A` for
            // writing: the lock the failing try holds.
            container.add_later(Pair { a: A, b: B }).unwrap();

            let woken = Arc::new(Woken::default());
            let waker = Waker::from(woken.clone());
            let mut lock = pin!(container.lock_view_async(&a));
            let ready = matches!(
                lock.as_mut().poll(&mut Context::from_waker(&waker)),
                Poll::Ready(_)
            );
            trying.join().unwrap();
            assert!(
                ready || woken.0.load(Ordering::SeqCst),
                "the task waits for a lock that is free, and nobody will wake it"
            );
        });
    }
}
