use std::sync::atomic::{AtomicU64, Ordering};

/// The number of a round of changes. A later round has a larger tick.
///
/// 64 bits, so that it never wraps: at a million rounds a second that would take more than
/// 500,000 years.
pub type Tick = u64;

/// Counts the rounds of changes of a container.
///
/// A round is everything that one thread changes in an object type while it holds that object
/// type locked for writing.
#[derive(Default)]
pub(crate) struct ChangeClock {
    latest: AtomicU64,
}

impl ChangeClock {
    /// Starts a round of changes and returns its tick.
    ///
    /// The caller holds the object type it is about to change locked for writing. A thread
    /// that locks the object type afterwards then finds this tick in [`latest`](Self::latest).
    pub(crate) fn next(&self) -> Tick {
        self.latest.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// The tick of the round of changes that was started last.
    // Inlined into the code that enters a session, which is built in the caller's crate: a
    // function that is not generic is a call from there otherwise.
    #[inline]
    pub(crate) fn latest(&self) -> Tick {
        self.latest.load(Ordering::Relaxed)
    }
}
