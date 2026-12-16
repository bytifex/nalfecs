//! Detection of deadlocks between tasks, and between tasks and threads.
//!
//! Threads alone cannot deadlock each other: a thread that holds a view
//! never waits for a lock (`lock_tracking` makes sure), and a thread
//! acquiring a view takes its locks in one fixed order. Tasks break both:
//! [`Container::lock_view_async`](crate::Container::lock_view_async) lets a
//! task hold views across `.await`s, and lock more later, in any order. Two
//! tasks that each hold what the other one awaits, or a task and a thread
//! acquiring a view, then wait for each other forever, and nothing would
//! wake them.
//!
//! So each `Container` keeps a [`WaitGraph`]: the locks held by the views of
//! tasks, the locks tasks are waiting for, and the locks a thread holds and
//! waits for when it has to block in the middle of acquiring a view (or of
//! applying operations). Whoever registers a wait looks for a cycle of
//! owners, each waiting for locks the next one holds; finding one, it panics
//! instead of waiting forever.
//!
//! No cycle can close unnoticed: every member of a cycle registers what it
//! holds before (or when) it registers its wait, so the last one to register
//! its wait, under the graph's mutex, sees the whole cycle.
//!
//! Owners are told apart by their [`Waker`] (tasks) or [`ThreadId`]
//! (threads). Tasks polled with [`Waker::noop`] cannot be told apart, so
//! they are not tracked. Branches of one task (`join!`, `select!`) share its
//! waker, so they count as that task. Views locked by
//! [`Container::lock_view`](crate::Container::lock_view) or
//! [`Container::try_lock_view`](crate::Container::try_lock_view) are not
//! tracked once locked: a thread holding one cannot wait for a lock.

use std::{task::Waker, thread::ThreadId};

use parking_lot::Mutex;

use crate::__private::ComponentAccessType;

/// One lock of a `Container`: an object type's object positions, or one of
/// its component containers. Ordered as views take them: by object type,
/// then the object positions, then the components by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LockKey {
    pub(crate) position: usize,
    pub(crate) lock: u32,
}

/// A lock, and how it is (or is to be) held.
pub(crate) type Need = (LockKey, ComponentAccessType);

/// The id of the object positions' lock within an object type.
pub const OBJECTS_LOCK: u32 = 0;

/// The id of the lock of the component container `id` within an object
/// type.
#[inline(always)]
pub const fn component_lock(id: u16) -> u32 {
    id as u32 + 1
}

/// Sorts `needs` in lock order, and keeps one entry per lock: for writing,
/// if any of them writes it.
pub(crate) fn merge(mut needs: Vec<Need>) -> Vec<Need> {
    needs.sort_unstable_by_key(|&(key, _)| key);
    needs.dedup_by(|later, earlier| {
        if later.0 != earlier.0 {
            return false;
        }
        if later.1 == ComponentAccessType::Mutable {
            earlier.1 = ComponentAccessType::Mutable;
        }
        true
    });
    needs
}

/// Whoever holds or waits for locks.
#[derive(Clone)]
pub(crate) enum Owner {
    Task(Waker),
    Thread(ThreadId),
}

impl Owner {
    /// The task polled with `waker`, unless it cannot be told apart from
    /// other tasks: a waker without data, like [`Waker::noop`], wakes the
    /// same way whatever task it is given to. (`will_wake` cannot spot
    /// `Waker::noop`: its vtable need not have one address.)
    pub(crate) fn task(waker: &Waker) -> Option<Self> {
        (!waker.data().is_null()).then(|| Self::Task(waker.clone()))
    }

    fn thread() -> Self {
        Self::Thread(std::thread::current().id())
    }

    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Task(a), Self::Task(b)) => a.will_wake(b),
            (Self::Thread(a), Self::Thread(b)) => a == b,
            _ => false,
        }
    }
}

/// The task a view is locked for, when a task locks it: its locks are
/// recorded as the task's. `waited` is the task's wait for them, forgotten
/// as they are recorded.
pub struct Holder {
    pub(crate) owner: Owner,
    pub(crate) waited: Option<u64>,
}

/// Locks someone holds.
struct Holding {
    id: u64,
    owner: Owner,
    locks: Vec<Need>,
}

/// Locks someone waits for.
struct Waiting {
    id: u64,
    owner: Owner,
    needs: Vec<Need>,
    /// The lock a thread is blocked on. A thread blocked on writing a lock
    /// keeps others from reading it too, as a waiting writer goes first.
    blocked_on: Option<Need>,
}

#[derive(Default)]
struct Graph {
    next_id: u64,
    holdings: Vec<Holding>,
    waitings: Vec<Waiting>,
}

/// Found by [`WaitGraph::wait`]: the waiter would wait forever.
#[derive(Debug)]
pub(crate) struct Deadlock;

/// What tasks, and threads blocked while acquiring locks, hold and wait for.
/// Only held for short moments, never while waiting for another lock.
#[derive(Default)]
pub(crate) struct WaitGraph(Mutex<Graph>);

impl WaitGraph {
    /// Records that `owner` holds `locks`, until the returned guard is
    /// dropped. Also forgets the wait `waited`, if given: the owner got what
    /// it waited for.
    pub(crate) fn hold(
        &self,
        owner: Owner,
        locks: Vec<Need>,
        waited: Option<u64>,
    ) -> HoldingGuard<'_> {
        let mut graph = self.0.lock();
        if let Some(waited) = waited {
            graph.forget_waiting(waited);
        }
        let id = graph.id();
        graph.holdings.push(Holding { id, owner, locks });
        HoldingGuard { graph: self, id }
    }

    /// Records that `owner` waits for `needs`, replacing the wait `id` if
    /// given, and returns the wait's id; forget it with
    /// [`WaitGraph::forget_waiting`].
    ///
    /// # Errors
    ///
    /// [`Deadlock`] if the owners `owner` waits for wait, directly or
    /// through others, for `owner`. The wait is not recorded then.
    pub(crate) fn wait(
        &self,
        id: Option<u64>,
        owner: Owner,
        needs: Vec<Need>,
    ) -> Result<u64, Deadlock> {
        let mut graph = self.0.lock();
        if let Some(id) = id {
            graph.forget_waiting(id);
        }
        let id = graph.id();
        graph.waitings.push(Waiting {
            id,
            owner: owner.clone(),
            needs,
            blocked_on: None,
        });
        if graph.closes_a_cycle(&owner) {
            graph.forget_waiting(id);
            return Err(Deadlock);
        }
        Ok(id)
    }

    /// Forgets the wait `id`.
    pub(crate) fn forget_waiting(&self, id: u64) {
        self.0.lock().forget_waiting(id);
    }

    /// Records that the current thread, acquiring `needs` in order, holds
    /// those before `blocked_on` and is about to block on it, until the
    /// returned guard is dropped.
    ///
    /// # Errors
    ///
    /// [`Deadlock`] if it would wait forever. Nothing is recorded then.
    fn block(&self, needs: Vec<Need>, blocked_on: Need) -> Result<BlockedGuard<'_>, Deadlock> {
        let owner = Owner::thread();
        let (held, needed) = needs.split_at(needs.partition_point(|(key, _)| *key < blocked_on.0));
        let (held, needed) = (held.to_vec(), needed.to_vec());

        let mut graph = self.0.lock();
        let holding = graph.id();
        graph.holdings.push(Holding {
            id: holding,
            owner: owner.clone(),
            locks: held,
        });
        let waiting = graph.id();
        graph.waitings.push(Waiting {
            id: waiting,
            owner: owner.clone(),
            needs: needed,
            blocked_on: Some(blocked_on),
        });
        let guard = BlockedGuard {
            graph: self,
            holding,
            waiting,
        };
        if graph.closes_a_cycle(&owner) {
            drop(graph);
            drop(guard);
            return Err(Deadlock);
        }
        Ok(guard)
    }
}

impl Graph {
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn forget_waiting(&mut self, id: u64) {
        self.waitings.retain(|waiting| waiting.id != id);
    }

    fn forget_holding(&mut self, id: u64) {
        self.holdings.retain(|holding| holding.id != id);
    }

    /// Whether `start`, which just registered a wait, waits for itself
    /// through the owners it waits for.
    fn closes_a_cycle(&self, start: &Owner) -> bool {
        let mut visited: Vec<&Owner> = vec![start];
        let mut to_visit: Vec<&Owner> = vec![start];
        while let Some(owner) = to_visit.pop() {
            for waiting in self.waitings.iter().filter(|w| w.owner.is(owner)) {
                for blocker in self.blockers(waiting) {
                    if blocker.is(start) {
                        return true;
                    }
                    if !visited.iter().any(|seen| seen.is(blocker)) {
                        visited.push(blocker);
                        to_visit.push(blocker);
                    }
                }
            }
        }
        false
    }

    /// The owners keeping `waiting` from getting its locks: those holding
    /// one of them in a conflicting way, and threads blocked on writing one
    /// it reads, as a waiting writer goes first. Writers waiting for the
    /// same lock are not counted: they only queue for it, and one of them
    /// gets it once its holders let go.
    fn blockers<'g>(&'g self, waiting: &'g Waiting) -> impl Iterator<Item = &'g Owner> {
        let held = self
            .holdings
            .iter()
            .filter(|holding| conflict(&waiting.needs, &holding.locks))
            .map(|holding| &holding.owner);
        let blocked = self
            .waitings
            .iter()
            .filter(|other| {
                other.id != waiting.id
                    && other.blocked_on.is_some_and(|(key, access)| {
                        access == ComponentAccessType::Mutable
                            && waiting
                                .needs
                                .contains(&(key, ComponentAccessType::Immutable))
                    })
            })
            .map(|other| &other.owner);
        held.chain(blocked)
    }
}

/// Whether a lock is in both, and one of them writes it. Both are sorted.
fn conflict(needs: &[Need], locks: &[Need]) -> bool {
    needs.iter().any(|&(key, access)| {
        locks
            .binary_search_by_key(&key, |&(held, _)| held)
            .is_ok_and(|found| {
                access == ComponentAccessType::Mutable
                    || locks[found].1 == ComponentAccessType::Mutable
            })
    })
}

/// Forgets a [`WaitGraph::hold`] when dropped.
pub(crate) struct HoldingGuard<'g> {
    graph: &'g WaitGraph,
    id: u64,
}

impl Drop for HoldingGuard<'_> {
    fn drop(&mut self) {
        self.graph.0.lock().forget_holding(self.id);
    }
}

/// Forgets a [`WaitGraph::block`] when dropped.
struct BlockedGuard<'g> {
    graph: &'g WaitGraph,
    holding: u64,
    waiting: u64,
}

impl Drop for BlockedGuard<'_> {
    fn drop(&mut self) {
        let mut graph = self.graph.0.lock();
        graph.forget_holding(self.holding);
        graph.forget_waiting(self.waiting);
    }
}

/// How a thread acquiring locks in order waits for one that is held: it
/// registers with the container's wait graph first, so that a deadlock with tasks is
/// found instead of waited out.
#[derive(Clone, Copy)]
pub struct Blocking<'a> {
    graph: &'a WaitGraph,
    /// Every lock being acquired, sorted (see [`merge`]).
    needs: &'a dyn Fn() -> Vec<Need>,
    /// The object type whose locks are taken now.
    position: usize,
}

impl<'a> Blocking<'a> {
    pub(crate) fn new(graph: &'a WaitGraph, needs: &'a dyn Fn() -> Vec<Need>) -> Self {
        Self {
            graph,
            needs,
            position: 0,
        }
    }

    /// For the locks of the object type at `position`.
    pub(crate) fn at(self, position: usize) -> Self {
        Self { position, ..self }
    }

    /// Waits for the lock `lock` of the current object type with `block`,
    /// which `try_lock` just failed to get.
    ///
    /// # Panics
    ///
    /// If waiting would deadlock.
    #[track_caller]
    pub(crate) fn wait<G>(
        self,
        lock: u32,
        access: ComponentAccessType,
        block: impl FnOnce() -> G,
    ) -> G {
        let key = LockKey {
            position: self.position,
            lock,
        };
        match self.graph.block((self.needs)(), (key, access)) {
            Ok(_registered) => block(),
            Err(Deadlock) => panic!(
                "nalfecs: deadlock: this thread waits for a component lock held by a task (from \
                 `Container::lock_view_async`) that waits, directly or through other tasks, for \
                 locks this thread holds. Lock the views a task needs together, or drop the \
                 views it holds before it awaits another."
            ),
        }
    }
}

/// The message of the panic of a task whose wait would deadlock.
pub(crate) const TASK_DEADLOCK: &str = "nalfecs: deadlock: this task waits for a view whose locks \
     are held by tasks (or a thread) waiting, directly or through others, for locks this task \
     holds, so none of them would ever get them. Lock the views a task needs together \
     (`container.lock_view_async((&a, &b))`), or drop the views it holds before it awaits \
     another. Branches of one task, like those of `join!` and `select!`, count as that task.";

#[cfg(test)]
mod tests {
    use std::{sync::Arc, task::Wake};

    use super::*;

    struct Task;

    #[allow(
        clippy::manual_noop_waker,
        reason = "each task needs a waker of its own, which `Waker::noop` is not"
    )]
    impl Wake for Task {
        fn wake(self: Arc<Self>) {}
    }

    fn task() -> Owner {
        Owner::task(&Waker::from(Arc::new(Task))).unwrap()
    }

    fn lock(lock: u32, access: ComponentAccessType) -> Need {
        (LockKey { position: 0, lock }, access)
    }

    const READ: ComponentAccessType = ComponentAccessType::Immutable;
    const WRITE: ComponentAccessType = ComponentAccessType::Mutable;

    #[test]
    fn merge_sorts_and_keeps_the_strongest_access() {
        assert_eq!(
            merge(vec![
                lock(2, READ),
                lock(1, READ),
                lock(2, WRITE),
                lock(1, READ)
            ]),
            [lock(1, READ), lock(2, WRITE)]
        );
    }

    #[test]
    fn two_tasks_waiting_for_each_other_deadlock() {
        let graph = WaitGraph::default();
        let (first, second) = (task(), task());
        let _a = graph.hold(first.clone(), vec![lock(1, WRITE)], None);
        let _b = graph.hold(second.clone(), vec![lock(2, WRITE)], None);
        assert!(graph.wait(None, first, vec![lock(2, WRITE)]).is_ok());
        assert!(graph.wait(None, second, vec![lock(1, WRITE)]).is_err());
    }

    #[test]
    fn readers_do_not_block_readers() {
        let graph = WaitGraph::default();
        let (first, second) = (task(), task());
        let _a = graph.hold(first.clone(), vec![lock(1, READ)], None);
        let _b = graph.hold(second.clone(), vec![lock(2, WRITE)], None);
        assert!(graph.wait(None, first, vec![lock(2, READ)]).is_ok());
        assert!(graph.wait(None, second, vec![lock(1, READ)]).is_ok());
    }

    #[test]
    fn a_task_waiting_for_its_own_view_deadlocks() {
        let graph = WaitGraph::default();
        let owner = task();
        let _a = graph.hold(owner.clone(), vec![lock(1, READ)], None);
        assert!(graph.wait(None, owner, vec![lock(1, WRITE)]).is_err());
    }

    #[test]
    fn a_wait_ends_when_its_holder_lets_go() {
        let graph = WaitGraph::default();
        let (first, second) = (task(), task());
        let a = graph.hold(first.clone(), vec![lock(1, WRITE)], None);
        let _b = graph.hold(second.clone(), vec![lock(2, WRITE)], None);
        let waiting = graph.wait(None, first, vec![lock(2, WRITE)]).unwrap();
        drop(a);
        assert!(
            graph
                .wait(None, second.clone(), vec![lock(1, WRITE)])
                .is_ok()
        );
        graph.forget_waiting(waiting);
    }

    #[test]
    fn a_thread_blocked_on_writing_keeps_readers_out() {
        let graph = WaitGraph::default();
        let (holder, reader) = (task(), task());
        // `holder` reads lock 1, which the thread is blocked on writing, and
        // `reader` holds lock 2, which `holder` waits for.
        let _a = graph.hold(holder.clone(), vec![lock(1, READ)], None);
        let _b = graph.hold(reader.clone(), vec![lock(2, WRITE)], None);
        let _blocked = graph
            .block(vec![lock(1, WRITE)], lock(1, WRITE))
            .ok()
            .unwrap();
        assert!(graph.wait(None, holder, vec![lock(2, READ)]).is_ok());
        // `reader` cannot read lock 1 past the blocked writer.
        assert!(graph.wait(None, reader, vec![lock(1, READ)]).is_err());
    }

    #[test]
    fn threads_blocked_on_writing_one_lock_only_queue() {
        let graph = WaitGraph::default();
        let holder = task();
        let _a = graph.hold(holder, vec![lock(1, WRITE)], None);
        let first = graph
            .block(vec![lock(1, WRITE)], lock(1, WRITE))
            .ok()
            .unwrap();
        // Another thread, with the same needs: registered from this one,
        // which only matters for telling owners apart.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(graph.block(vec![lock(1, WRITE)], lock(1, WRITE)).is_ok());
            });
        });
        drop(first);
    }

    #[test]
    fn noop_wakers_are_not_tracked() {
        assert!(Owner::task(Waker::noop()).is_none());
    }
}
