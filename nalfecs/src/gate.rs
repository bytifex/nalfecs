use parking_lot::{RecursiveRwLock, RecursiveRwLockWriteGuard, RwLock, RwLockWriteGuard};

use crate::{WouldBlock, view::WhenLocked};

/// What threads pass before they take their first lock, and what a thread closes while it waits
/// for the others to release theirs.
///
/// A thread that holds locks already doesn't pass the gate again. So while the gate is closed,
/// the lock holders can go on and finish, and no new ones start.
#[derive(Default)]
pub(crate) struct Gate {
    /// Read to pass, written to close. A thread waiting to close keeps others from passing.
    lock: RwLock<()>,
}

impl Gate {
    /// Returns once the gate is open.
    ///
    /// With [`WhenLocked::GiveUp`] it fails if the gate is closed or about to be.
    pub(crate) fn pass(&self, when_locked: WhenLocked) -> Result<(), WouldBlock> {
        match when_locked {
            WhenLocked::Wait => drop(self.lock.read()),
            WhenLocked::GiveUp => drop(self.lock.try_read().ok_or(WouldBlock)?),
        }

        Ok(())
    }

    /// Locks `lock` for writing, and closes the gate for as long as it has to wait for that.
    ///
    /// The lock's readers can then finish, and no thread without a lock becomes a new reader,
    /// so the wait ends.
    pub(crate) fn write<'a, T: ?Sized>(
        &self,
        lock: &'a RecursiveRwLock<T>,
    ) -> RecursiveRwLockWriteGuard<'a, T> {
        if let Some(guard) = lock.try_write() {
            return guard;
        }

        let closed_gate = self.close();
        let guard = lock.write();
        closed_gate.open();

        guard
    }

    /// Closes the gate, after the threads that are passing it are through.
    fn close(&self) -> ClosedGate<'_> {
        ClosedGate {
            guard: self.lock.write(),
        }
    }
}

/// Keeps a [`Gate`] closed for as long as it exists.
struct ClosedGate<'a> {
    guard: RwLockWriteGuard<'a, ()>,
}

impl ClosedGate<'_> {
    /// Opens the gate for the threads that wait at it, before any thread that arrives later
    /// can close it again.
    fn open(self) {
        RwLockWriteGuard::unlock_fair(self.guard);
    }
}
