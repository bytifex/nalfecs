use std::marker::PhantomData;

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentContainerId, ComponentList, ObjectContainerIndex, ObjectIndex,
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
    /// The id of the component container of each entry of the list, in list order. No two of
    /// them are the same: the components are all written at the same time.
    component_container_ids: SboVec<ComponentContainerId, 8>,
}

/// `ids` are the ids of the component containers of a component list, in list order.
///
/// # Panics
///
/// If two of them are the same, which is a list that names a component type twice: a bulk
/// update writes all the components of an object at the same time.
#[track_caller]
pub(crate) fn assert_no_component_type_twice(ids: &[ComponentContainerId]) {
    assert!(
        ids.iter()
            .enumerate()
            .all(|(position, id)| !ids[..position].contains(id)),
        "a bulk update can't name a component type twice"
    );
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
                assert_no_component_type_twice(&part.component_container_ids);

                BulkUpdatePart {
                    object_container_index: part.object_container_index,
                    component_container_ids: part.component_container_ids.clone(),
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
        let (indices, mut all_component_containers) = objects.split_mut();

        // No two ids are the same, so each component container is taken once.
        let mut component_containers = part.component_container_ids.iter().map(|id| {
            all_component_containers
                .get_mut(usize::from(*id))
                .and_then(Option::take)
        });
        let Some(mut slices) = L::slices_mut(&mut component_containers) else {
            return;
        };

        for position in 0..indices.len() {
            let (Some(&index), Some(components)) =
                (indices.get(position), L::muts(&mut slices, position, tick))
            else {
                continue;
            };

            (self.update)(
                ObjectIndex::new(part.object_container_index, index),
                components,
            );
        }
    }
}
