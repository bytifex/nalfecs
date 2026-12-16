//! Detection of lock usage that can deadlock.
//!
//! Every thread keeps count of the component views it holds. While it holds
//! one, an operation that blocks on component locks (locking another view,
//! `Container::apply_pending`) can deadlock, either on the thread's
//! own view or together with other threads. Those operations panic instead of
//! risking a silent hang, in every build profile: the bookkeeping is a
//! thread-local counter, negligible next to acquiring the locks. Queuing
//! operations, `try_lock_view` and `lock_view_async` never block on
//! component locks, so they stay allowed.

use std::cell::Cell;

thread_local! {
    static HELD_VIEWS: Cell<usize> = const { Cell::new(0) };
    static ACQUIRING_VIEW: Cell<bool> = const { Cell::new(false) };
    static APPLYING: Cell<usize> = const { Cell::new(0) };
}

/// Marks that the current thread applies queued operations, for as long as
/// it lives: it holds every lock of an object type for writing, and runs the
/// closures of `update_later` and `update_all_later`. A closure that locked
/// anything would wait for itself, or break the lock order, so locking
/// panics then ([`assert_not_applying`]).
pub(crate) struct Applying(());

impl Applying {
    #[inline]
    pub(crate) fn enter() -> Self {
        APPLYING.with(|applying| applying.set(applying.get() + 1));
        Self(())
    }
}

impl Drop for Applying {
    #[inline]
    fn drop(&mut self) {
        APPLYING.with(|applying| applying.set(applying.get() - 1));
    }
}

/// Whether the current thread runs the closures of queued updates.
#[inline]
pub(crate) fn applying() -> bool {
    APPLYING.with(Cell::get) > 0
}

/// Panics if the current thread runs the closures of queued updates: then it
/// holds every lock of an object type for writing, so `operation`, which
/// takes locks, would wait for itself, or break the order locks are taken
/// in.
#[inline]
#[track_caller]
pub fn assert_not_applying(operation: &str) {
    if applying() {
        panic!(
            "nalfecs: {operation} from the closure of `update_later` or `update_all_later` \
             would deadlock: the closure runs while its object type is locked for writing. \
             Read what it needs before queuing it, and move it in; queuing (`add_later`, \
             `remove_later`, `update_all_later`) is fine."
        );
    }
}

/// Registers a held view on the current thread for as long as it lives.
/// Views hold `parking_lot` guards, which are not `Send`, so this is always
/// dropped on the thread that created it.
pub(crate) struct HeldView(());

impl HeldView {
    #[inline]
    pub(crate) fn new() -> Self {
        HELD_VIEWS.with(|held| held.set(held.get() + 1));
        Self(())
    }
}

impl Drop for HeldView {
    #[inline]
    fn drop(&mut self) {
        HELD_VIEWS.with(|held| held.set(held.get() - 1));
    }
}

/// Marks that the current thread is acquiring one view that spans several
/// object containers, so the partial views it already holds do not count as
/// "another view".
pub(crate) struct ViewAcquisition {
    was_acquiring: bool,
}

impl ViewAcquisition {
    #[inline]
    #[track_caller]
    pub(crate) fn start() -> Self {
        assert_can_block_on_locks("locking a component view");

        Self {
            was_acquiring: ACQUIRING_VIEW.with(|acquiring| acquiring.replace(true)),
        }
    }
}

impl Drop for ViewAcquisition {
    #[inline]
    fn drop(&mut self) {
        ACQUIRING_VIEW.with(|acquiring| acquiring.set(self.was_acquiring));
    }
}

/// Panics if the current thread holds a component view, because `operation`
/// would then wait for component locks while holding some, which can
/// deadlock.
#[inline]
#[track_caller]
pub fn assert_can_block_on_locks(operation: &str) {
    assert_not_applying(operation);
    let held = HELD_VIEWS.with(Cell::get);
    let acquiring = ACQUIRING_VIEW.with(Cell::get);
    if held > 0 && !acquiring {
        panic!(
            "nalfecs: {operation} while this thread holds a component view can deadlock. \
             Drop the view first, lock the views together \
             (`container.lock_view((&a, &b))`), or use `Container::try_lock_view`. \
             In async code, the view may be held by another task on this thread: \
             use `Container::lock_view_async`."
        );
    }
}
