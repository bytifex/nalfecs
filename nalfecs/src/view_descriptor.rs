use std::{
    marker::PhantomData,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentList, ObjectContainer, ObjectContainerIndex, component_list::ComponentLocation,
    container::ObjectContainers, tick::Tick,
};

/// The object containers of a `Container` that store every component type of the list `L`, and
/// where they store them.
///
/// Creating it looks the component types up once, so that views created from it don't have to.
///
/// It also remembers when a view was last taken with it, which is what
/// [`ComponentRef::change`](crate::ComponentRef::change) compares against. A clone starts with
/// the same memory and then keeps its own.
pub struct ViewDescriptor<L> {
    pub(crate) object_containers: Arc<ObjectContainers>,
    pub(crate) parts: SboVec<ViewDescriptorPart, 8>,
    _component_list: PhantomData<fn() -> L>,
}

impl<L: ComponentList> ViewDescriptor<L> {
    pub(crate) fn new(object_containers: &Arc<ObjectContainers>) -> Self {
        let parts = object_containers
            .iter_with_index()
            .filter_map(|(object_container_index, object_container)| {
                ViewDescriptorPart::new::<L>(object_container_index, object_container.as_ref())
            })
            .collect();

        Self {
            object_containers: Arc::clone(object_containers),
            parts,
            _component_list: PhantomData,
        }
    }
}

impl<L> Clone for ViewDescriptor<L> {
    fn clone(&self) -> Self {
        Self {
            object_containers: Arc::clone(&self.object_containers),
            parts: self.parts.clone(),
            _component_list: PhantomData,
        }
    }
}

/// Where one object container stores the components of a list.
pub(crate) struct ViewDescriptorPart {
    pub(crate) object_container_index: ObjectContainerIndex,
    /// Where the component of each entry of the list is stored, in list order.
    pub(crate) component_locations: SboVec<ComponentLocation, 8>,
    /// The tick of the latest round of changes that the last view of this part could see.
    last_visit: AtomicU32,
}

impl Clone for ViewDescriptorPart {
    fn clone(&self) -> Self {
        Self {
            object_container_index: self.object_container_index,
            component_locations: self.component_locations.clone(),
            last_visit: AtomicU32::new(self.last_visit.load(Ordering::Relaxed)),
        }
    }
}

impl ViewDescriptorPart {
    /// Returns `None` if the list `L` doesn't cover `object_container`.
    fn new<L: ComponentList>(
        object_container_index: ObjectContainerIndex,
        object_container: &dyn ObjectContainer,
    ) -> Option<Self> {
        let mut component_locations = SboVec::new();
        L::locate(
            &mut |component_type| object_container.component_container_id(component_type),
            &mut component_locations,
        )?;

        Some(Self {
            object_container_index,
            component_locations,
            last_visit: AtomicU32::new(0),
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
