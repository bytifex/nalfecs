use std::sync::atomic::{AtomicU64, Ordering};

use crate::GenerationalSlotMapIndex;

/// Identifies one [`Container`](crate::Container) (shared by its clones), so
/// indices made by one container are never mistaken for another's.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) struct ContainerId(u64);

impl ContainerId {
    pub(crate) fn unique() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Index of an `ObjectContainer` inside `Container`. Only valid for the
/// `Container` (and its clones) that made it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjectContainerIndex {
    pub(crate) container_id: ContainerId,
    pub(crate) slot: GenerationalSlotMapIndex,
}
