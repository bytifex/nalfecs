//! What the current thread holds of nalfecs' locks. A thread that would wait for a lock it holds
//! itself panics instead.

use std::marker::PhantomData;

// For Android, clippy 1.100 asks for `const` initializers although these are `const` already.
#[allow(clippy::missing_const_for_thread_local)]
mod thread_locals {
    use std::cell::Cell;

    thread_local! {
        pub(super) static HELD_VIEWS: Cell<usize> = const { Cell::new(0) };
        pub(super) static APPLYING: Cell<bool> = const { Cell::new(false) };
    }
}

use thread_locals::{APPLYING, HELD_VIEWS};

/// Panics if the current thread holds a view or is applying queued operations.
///
/// `misuse` says what the thread must not do then, and `advice` what it can do instead. Both
/// go into the panic message.
#[track_caller]
pub(crate) fn assert_holds_no_lock(misuse: &str, advice: &str) {
    assert!(
        HELD_VIEWS.get() == 0,
        "{misuse} while this thread holds a view; {advice}"
    );
    assert!(
        !APPLYING.get(),
        "{misuse} while this thread applies queued operations; {advice}"
    );
}

/// The number of views that the current thread holds.
pub(crate) fn held_views() -> usize {
    HELD_VIEWS.get()
}

/// Counts one view among those the current thread holds, for as long as it exists.
pub(crate) struct ViewScope {
    is_outermost: bool,
    /// The count belongs to the thread that entered the scope.
    _not_send: PhantomData<*const ()>,
}

impl ViewScope {
    /// # Panics
    ///
    /// If the current thread is applying queued operations.
    #[track_caller]
    pub(crate) fn enter() -> Self {
        assert!(
            !APPLYING.get(),
            "a view can't be taken while this thread applies queued operations, e.g. in the \
             `Drop` of a removed component"
        );

        let held_views = HELD_VIEWS.get();
        HELD_VIEWS.set(held_views + 1);
        Self {
            is_outermost: held_views == 0,
            _not_send: PhantomData,
        }
    }

    /// Whether the current thread held no view when it entered this scope.
    pub(crate) fn is_outermost(&self) -> bool {
        self.is_outermost
    }
}

impl Drop for ViewScope {
    fn drop(&mut self) {
        HELD_VIEWS.set(HELD_VIEWS.get() - 1);
    }
}

/// Marks the current thread as applying queued operations, for as long as it exists.
pub(crate) struct ApplyScope {
    /// The mark belongs to the thread that entered the scope.
    _not_send: PhantomData<*const ()>,
}

impl ApplyScope {
    /// # Panics
    ///
    /// If the current thread holds a view, or is applying queued operations already.
    #[track_caller]
    pub(crate) fn enter() -> Self {
        assert!(
            HELD_VIEWS.get() == 0,
            "queued operations can't be applied while this thread holds a view; drop the view \
             first"
        );
        assert!(
            !APPLYING.get(),
            "this thread is applying queued operations already"
        );

        APPLYING.set(true);
        Self {
            _not_send: PhantomData,
        }
    }

    /// Like [`enter`](Self::enter), but returns `None` where that panics.
    pub(crate) fn try_enter() -> Option<Self> {
        (HELD_VIEWS.get() == 0 && !APPLYING.get()).then(Self::enter)
    }
}

impl Drop for ApplyScope {
    fn drop(&mut self) {
        APPLYING.set(false);
    }
}
