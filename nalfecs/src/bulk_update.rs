use std::marker::PhantomData;

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentList, ObjectContainerIndex, ObjectIndex, component_list::ComponentLocation,
    object_container::ErasedObjects, pending::PendingOperation, tick::Tick,
    view_descriptor::ViewDescriptorPart,
};

/// Calls a closure for every object of some object containers, with the object's components
/// of the list `L` for writing.
pub(crate) struct BulkUpdate<L, F> {
    parts: SboVec<BulkUpdatePart, 8>,
    update: F,
    _component_list: PhantomData<fn() -> L>,
}

/// Where one object container stores the components of the list.
struct BulkUpdatePart {
    object_container_index: ObjectContainerIndex,
    /// Where the component of each entry of the list is stored, in list order. No two of them
    /// are in the same component container: they are all written at the same time.
    component_locations: SboVec<ComponentLocation, 8>,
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
                let ids: SboVec<_, 8> = part
                    .component_locations
                    .iter()
                    .filter_map(|location| location.component_container_id())
                    .collect();
                assert!(
                    ids.iter()
                        .enumerate()
                        .all(|(position, id)| !ids[..position].contains(id)),
                    "a bulk update can't name a component type twice"
                );

                BulkUpdatePart {
                    object_container_index: part.object_container_index,
                    component_locations: part.component_locations.clone(),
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

    fn apply(&mut self, n: usize, objects: &mut dyn ErasedObjects, tick: Tick) {
        let part = &self.parts[n];
        let (object_indices, mut all_component_containers) = objects.split_mut();

        // No two locations name the same component container, so each one is taken once.
        let mut component_containers = part.component_locations.iter().map(|location| {
            let component_container = location.component_container_id().and_then(|id| {
                all_component_containers
                    .get_mut(usize::from(id))
                    .and_then(Option::take)
            });

            (*location, component_container)
        });
        let Some(mut slices) = L::slices_mut(&mut component_containers) else {
            return;
        };

        for position in 0..object_indices.len() {
            let (Some(index), Some(components)) = (
                object_indices.index_at(position),
                L::muts(&mut slices, position, tick),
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
