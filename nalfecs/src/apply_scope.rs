//! Whether the current thread is applying queued operations. A thread that would then wait for
//! a lock it holds itself panics instead.
//!
//! This is kept per thread, and not in a [`Guard`]: applying runs from start to end on one
//! thread, and the code that runs meanwhile (queued closures, the `Drop` of removed components)
//! has no guard of the caller at hand.

use std::marker::PhantomData;

use crate::Guard;

// For Android, clippy 1.100 asks for a `const` initializer although this is `const` already.
#[allow(clippy::missing_const_for_thread_local)]
mod thread_locals {
    use std::cell::Cell;

    thread_local! {
        pub(super) static APPLYING: Cell<bool> = const { Cell::new(false) };
    }
}

use thread_locals::APPLYING;

/// Panics if the current thread is applying queued operations.
///
/// `misuse` says what the thread must not do then, and `advice` what it can do instead. Both
/// go into the panic message.
#[track_caller]
pub(crate) fn assert_not_applying(misuse: &str, advice: &str) {
    assert!(
        !APPLYING.get(),
        "{misuse} while this thread applies queued operations; {advice}"
    );
}

/// Marks the current thread as applying queued operations, for as long as it exists.
pub(crate) struct ApplyScope {
    /// The mark belongs to the thread that entered the scope.
    _not_send: PhantomData<*const ()>,
}

impl ApplyScope {
    /// # Panics
    ///
    /// If `guard` has a view, or if the current thread is applying queued operations already.
    #[track_caller]
    pub(crate) fn enter(guard: &Guard) -> Self {
        guard.assert_has_no_view("queued operations can't be applied");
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
    pub(crate) fn try_enter(guard: &Guard) -> Option<Self> {
        (guard.held_views() == 0 && !APPLYING.get()).then(|| {
            APPLYING.set(true);
            Self {
                _not_send: PhantomData,
            }
        })
    }
}

impl Drop for ApplyScope {
    fn drop(&mut self) {
        APPLYING.set(false);
    }
}
