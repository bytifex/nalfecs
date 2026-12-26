use std::{fmt, ops::Deref};

use crate::{
    Change, ComponentContainerId, ObjectIndex, session::SessionCore, tick::Tick,
    update_component::UpdateComponent, view_descriptors::LockedPart,
};

/// Where a view's components of one object type come from: the view's session, and what the
/// session recorded for that object type and the view's descriptor.
///
/// Both live in the session, so a view and a component reference only point to them.
#[derive(Clone, Copy)]
pub struct ComponentSource<'v> {
    pub(crate) session: &'v SessionCore<'v>,
    pub(crate) part: &'v LockedPart,
}

/// A component of an object, for reading. A change of it is queued.
pub struct ComponentRef<'v, C> {
    component: &'v C,
    /// The tick of the component's last change, if its changes are tracked.
    changed_at: Option<&'v Tick>,
    source: ComponentSource<'v>,
    /// The position of the component in its component container.
    position: usize,
    component_container_id: ComponentContainerId,
}

impl<'v, C> ComponentRef<'v, C> {
    #[inline]
    pub(crate) fn new(
        component: &'v C,
        changed_at: Option<&'v Tick>,
        source: ComponentSource<'v>,
        position: usize,
        component_container_id: ComponentContainerId,
    ) -> Self {
        Self {
            component,
            changed_at,
            source,
            position,
            component_container_id,
        }
    }
}

impl<C> ComponentRef<'_, C> {
    /// Whether the component changed since the previous view that was taken with the same
    /// view descriptor.
    pub fn change(&self) -> Change {
        match self.changed_at {
            Some(changed_at) if *changed_at > self.source.part.last_visit => Change::Changed,
            Some(_) => Change::Unchanged,
            None => Change::Untracked,
        }
    }

    /// Whether the component's object was added since the previous view that was taken with
    /// the same view descriptor. Such an object's tracked components also count as changed.
    ///
    /// `None` if the object's type doesn't record when its objects are added. It does if it
    /// has a `#[tracked]` field, and then for every component of the object, tracked or not.
    pub fn is_added(&self) -> Option<bool> {
        // Looked up on every call, and not kept in the reference: keeping it made every pass
        // over a view and every lookup slower, also for code that never asks.
        let part = self.source.part;
        let object_container = self.source.session.locked.object_container(part);
        let added_at = object_container.objects.added_at()?.get(self.position)?;

        Some(*added_at > part.last_visit)
    }
}

impl<C: 'static> ComponentRef<'_, C> {
    /// Queues a change of the component.
    ///
    /// `update` gets the component as it is when the change is applied. If the object is
    /// removed before that, `update` is dropped without being called.
    ///
    /// `update` runs while the object's type is locked for writing, so entering a session in
    /// it panics.
    pub fn update_later(&self, update: impl FnOnce(&mut C) + Send + 'static) {
        let session = self.source.session;
        let object_container = session.locked.object_container(self.source.part);
        let Some(&object_index) = object_container
            .objects
            .indices_by_position()
            .get(self.position)
        else {
            return;
        };

        session.guard.buffer(
            &session.container.shared().pending,
            UpdateComponent::new(
                ObjectIndex::new(object_container.index, object_index),
                self.component_container_id,
                update,
            ),
        );
    }
}

impl<C> Deref for ComponentRef<'_, C> {
    type Target = C;

    fn deref(&self) -> &C {
        self.component
    }
}

impl<C> Clone for ComponentRef<'_, C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C> Copy for ComponentRef<'_, C> {}

impl<C: fmt::Debug> fmt::Debug for ComponentRef<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComponentRef")
            .field("component", self.component)
            .finish_non_exhaustive()
    }
}
