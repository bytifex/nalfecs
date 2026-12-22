use std::{any::Any, marker::PhantomData};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentContainerId, ComponentList, ObjectContainerIndex, ObjectIndex,
    object_container::ErasedObjects, pending::PendingOperation,
    view_descriptor::ViewDescriptorPart,
};

/// Calls a closure for every object of some object containers, with the object's components
/// of the list `L` for writing.
pub(crate) struct BulkUpdate<L, F> {
    parts: SboVec<BulkUpdatePart, 8>,
    update: F,
    _component_list: PhantomData<fn() -> L>,
}

/// Where one object container stores the component types of the list.
struct BulkUpdatePart {
    object_container_index: ObjectContainerIndex,
    /// The component containers of the list's component types, in list order. Each is there
    /// once: they are all written at the same time.
    component_container_ids: SboVec<ComponentContainerId, 8>,
}

impl<L, F> BulkUpdate<L, F> {
    /// `parts` are the parts of a view descriptor for the list `L`.
    ///
    /// # Panics
    ///
    /// If the list names a component type twice.
    #[track_caller]
    pub(crate) fn new(parts: &[ViewDescriptorPart], update: F) -> Self {
        let parts = parts
            .iter()
            .map(|part| {
                let ids = &part.component_container_ids;
                assert!(
                    ids.iter()
                        .enumerate()
                        .all(|(position, id)| !ids[..position].contains(id)),
                    "a bulk update can't name a component type twice"
                );

                BulkUpdatePart {
                    object_container_index: part.object_container_index,
                    component_container_ids: ids.clone(),
                }
            })
            .collect();

        Self {
            parts,
            update,
            _component_list: PhantomData,
        }
    }
}

impl<L, F> PendingOperation for BulkUpdate<L, F>
where
    L: ComponentList,
    F: for<'m> FnMut(ObjectIndex, L::Muts<'m>) + Send,
{
    fn object_container_count(&self) -> usize {
        self.parts.len()
    }

    fn object_container_index(&self, n: usize) -> ObjectContainerIndex {
        self.parts[n].object_container_index
    }

    fn apply(&mut self, n: usize, objects: &mut dyn ErasedObjects) {
        let part = &self.parts[n];
        let (object_indices, mut all_component_containers) = objects.split_mut();

        // Each id is in the part once, so each component container is taken once.
        let component_containers = part
            .component_container_ids
            .iter()
            .map(|id| {
                all_component_containers
                    .get_mut(usize::from(*id))
                    .and_then(Option::take)
            })
            .collect::<Option<SboVec<&mut dyn Any, 8>>>();
        let Some(component_containers) = component_containers else {
            return;
        };
        let Some(mut slices) = L::slices_mut(&mut component_containers.into_iter()) else {
            return;
        };

        for position in 0..object_indices.len() {
            let (Some(index), Some(components)) = (
                object_indices.index_at(position),
                L::muts(&mut slices, position),
            ) else {
                continue;
            };

            (self.update)(
                ObjectIndex::new(part.object_container_index, index),
                components,
            );
        }
    }
}
