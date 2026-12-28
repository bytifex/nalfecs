/// Whether a component changed since the previous view that was taken with the same view
/// descriptor.
///
/// A component of a new object counts as changed.
/// [`ComponentRef::is_added`](crate::ComponentRef::is_added) tells a new object from one that
/// changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Changed,
    Unchanged,
    /// The changes of this component are not tracked in the object's type: its field is not
    /// marked [`#[tracked]`](macro@crate::object).
    Untracked,
}

impl Change {
    /// Whether the component may have changed: it did, or its changes are not tracked.
    pub fn possibly_changed(self) -> bool {
        !matches!(self, Self::Unchanged)
    }
}
