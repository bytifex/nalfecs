//! The mutexes and atomics of the protocols that coordinate threads without
//! component locks: committing and applying deferred operations
//! ([`PendingQueue`](crate::__private::PendingQueue)), publishing removals
//! ([`RemovalSubscribers`](crate::removal::RemovalSubscribers)) and handing
//! out change ticks ([`ChangeTicks`](crate::change_tick::ChangeTicks)).
//!
//! Built with `--cfg nalfecs_loom`, they are [loom](https://docs.rs/loom)'s, which
//! the tests in `loom_tests` use to check every interleaving of those
//! protocols. Otherwise they are `parking_lot`'s and `std`'s.

#[cfg(not(nalfecs_loom))]
pub(crate) use parking_lot::{Mutex, MutexGuard};
#[cfg(not(nalfecs_loom))]
pub(crate) use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[cfg(nalfecs_loom)]
pub(crate) use loom::sync::{
    MutexGuard,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// loom's mutex, with `parking_lot`'s API: locking cannot fail, as there is
/// no poisoning.
#[cfg(nalfecs_loom)]
#[derive(Debug, Default)]
pub(crate) struct Mutex<T>(loom::sync::Mutex<T>);

#[cfg(nalfecs_loom)]
impl<T> Mutex<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(loom::sync::Mutex::new(value))
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, T> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        self.0.try_lock().ok()
    }

    pub(crate) fn get_mut(&mut self) -> &mut T {
        self.0
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
