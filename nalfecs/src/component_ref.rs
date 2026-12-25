use std::{fmt, ops::Deref, sync::Arc};

use parking_lot::RecursiveRwLockReadGuard;

use crate::{
    Change, ComponentContainerId, ContainerGuard, ObjectContainerIndex, ObjectIndex,
    object_container::ErasedObjects, pending::PendingQueue, tick::Tick,
    update_component::UpdateComponent,
};

/// The object container that a view's components come from, locked for reading.
pub struct ComponentSource<'a> {
    pub(crate) object_container_index: ObjectContainerIndex,
    pub(crate) objects: RecursiveRwLockReadGuard<'a, dyn ErasedObjects>,
    pub(crate) pending: &'a Arc<PendingQueue>,
    /// The guard of the view's session.
    pub(crate) guard: &'a ContainerGuard,
    /// The tick of the latest round of changes that the previous view of the same view
    /// descriptor could see in this object container.
    pub(crate) last_visit: Tick,
}

/// A component of an object, for reading. A change of it is queued.
pub struct ComponentRef<'v, C> {
    component: &'v C,
    /// The tick of the component's last change, if its changes are tracked.
    changed_at: Option<&'v Tick>,
    source: &'v ComponentSource<'v>,
    /// The position of the component in its component container.
    position: usize,
    component_container_id: ComponentContainerId,
}

impl<'v, C> ComponentRef<'v, C> {
    #[inline]
    pub(crate) fn new(
        component: &'v C,
        changed_at: Option<&'v Tick>,
        source: &'v ComponentSource<'v>,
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
            Some(changed_at) if *changed_at > self.source.last_visit => Change::Changed,
            Some(_) => Change::Unchanged,
            None => Change::Untracked,
        }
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
        let Some(&object_index) = self.source.objects.indices_by_position().get(self.position)
        else {
            return;
        };

        self.source.guard.buffer(
            self.source.pending,
            UpdateComponent::new(
                ObjectIndex::new(self.source.object_container_index, object_index),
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
