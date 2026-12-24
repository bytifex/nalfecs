use std::{
    marker::PhantomData,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentContainerId, ComponentList, ObjectContainerIndex, container::ContainerShared,
    object_container::ObjectContainer, tick::Tick,
};

/// The object containers of a `Container` that the list `L` covers, and where they store its
/// components.
///
/// Creating it looks the component types up once, so that views created from it don't have to.
///
/// It also remembers when a view was last taken with it, which is what
/// [`ComponentRef::change`](crate::ComponentRef::change) compares against. A clone starts with
/// the same memory and then keeps its own.
pub struct ViewDescriptor<L> {
    pub(crate) container: Arc<ContainerShared>,
    pub(crate) parts: SboVec<ViewDescriptorPart, 8>,
    _component_list: PhantomData<fn() -> L>,
}

impl<L: ComponentList> ViewDescriptor<L> {
    pub(crate) fn new(container: &Arc<ContainerShared>) -> Self {
        let parts = container
            .object_containers
            .iter()
            .enumerate()
            .filter_map(|(position, object_container)| {
                ViewDescriptorPart::new::<L>(
                    ObjectContainerIndex::new(position),
                    object_container.as_ref(),
                )
            })
            .collect();

        Self {
            container: Arc::clone(container),
            parts,
            _component_list: PhantomData,
        }
    }
}

impl<L> Clone for ViewDescriptor<L> {
    fn clone(&self) -> Self {
        Self {
            container: Arc::clone(&self.container),
            parts: self.parts.clone(),
            _component_list: PhantomData,
        }
    }
}

/// Where one object container stores the components of a list.
pub(crate) struct ViewDescriptorPart {
    pub(crate) object_container_index: ObjectContainerIndex,
    /// The id of the component container of each entry of the list, in list order.
    pub(crate) component_container_ids: SboVec<ComponentContainerId, 8>,
    /// The tick of the latest round of changes that the last view of this part could see.
    last_visit: AtomicU64,
}

impl Clone for ViewDescriptorPart {
    fn clone(&self) -> Self {
        Self {
            object_container_index: self.object_container_index,
            component_container_ids: self.component_container_ids.clone(),
            last_visit: AtomicU64::new(self.last_visit.load(Ordering::Relaxed)),
        }
    }
}

impl ViewDescriptorPart {
    /// Returns `None` if the list `L` doesn't cover `object_container`.
    fn new<L: ComponentList>(
        object_container_index: ObjectContainerIndex,
        object_container: &dyn ObjectContainer,
    ) -> Option<Self> {
        let mut component_container_ids = SboVec::new();
        L::component_container_ids(
            &mut |component_type| object_container.component_container_id(component_type),
            &mut component_container_ids,
        )?;

        Some(Self {
            object_container_index,
            component_container_ids,
            last_visit: AtomicU64::new(0),
        })
    }

    /// Records that a view of this part can see the changes up to `latest`, and returns what
    /// the view before it could see.
    ///
    /// Two threads that take views of one descriptor at the same time may both get the older
    /// value. A descriptor stands for one visitor, so that is not guarded against.
    pub(crate) fn visit(&self, latest: Tick) -> Tick {
        let last_visit = self.last_visit.load(Ordering::Relaxed);
        self.last_visit.store(latest, Ordering::Relaxed);

        last_visit
    }
}
