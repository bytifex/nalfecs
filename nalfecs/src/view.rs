use std::{any::Any, marker::PhantomData, ops::Range};

use bytifex_utils::containers::sbo_vec::SboVec;
use parking_lot::{RecursiveRwLock, RecursiveRwLockReadGuard};

use crate::{
    ComponentList, ObjectContainer, ObjectIndex, ViewDescriptor, WouldBlock,
    component_ref::ComponentSource, container::ObjectContainers, gate::Gate, lock_scope::ViewScope,
    pending::PendingQueue, view_descriptor::ViewDescriptorPart,
};

/// Read access to the components of the list `L`, for every object that has all of them.
///
/// The components are locked for reading while the view exists.
pub struct View<'a, L> {
    // The fields are dropped in this order: the locks are released, then the view is no longer
    // counted for its thread, and then queued operations are applied.
    parts: SboVec<ViewPart<'a>, 8>,
    _scope: ViewScope,
    _try_apply_pending: TryApplyPendingOnDrop<'a>,
    _component_list: PhantomData<fn() -> L>,
}

/// Applies queued operations when it is dropped, as far as that needs no waiting.
struct TryApplyPendingOnDrop<'a> {
    pending: &'a PendingQueue,
    object_containers: &'a ObjectContainers,
}

impl Drop for TryApplyPendingOnDrop<'_> {
    fn drop(&mut self) {
        // An operation that panics during a panic would abort the program.
        if !std::thread::panicking() {
            self.pending.try_apply(self.object_containers);
        }
    }
}

/// What a lock taker does when a lock is held by a writer.
#[derive(Clone, Copy)]
pub(crate) enum WhenLocked {
    Wait,
    GiveUp,
}

impl<'a, L: ComponentList> View<'a, L> {
    /// Locks the components `descriptor` lists, in `object_containers`.
    ///
    /// If the current thread holds no view yet, it passes `gate` first. Before that, and when
    /// the view is dropped, it applies the operations in `pending` as far as that needs no
    /// waiting.
    ///
    /// Fails only with [`WhenLocked::GiveUp`].
    ///
    /// # Panics
    ///
    /// If `descriptor` was not created for `object_containers`, or if the current thread is
    /// applying queued operations.
    #[track_caller]
    pub(crate) fn lock(
        object_containers: &'a ObjectContainers,
        gate: &Gate,
        pending: &'a PendingQueue,
        descriptor: &'a ViewDescriptor<L>,
        when_locked: WhenLocked,
    ) -> Result<Self, WouldBlock> {
        pending.try_apply(object_containers);

        // Entered before any lock is taken, so that it panics instead of waiting.
        let scope = ViewScope::enter();
        if scope.is_outermost() {
            gate.pass(when_locked)?;
        }

        let parts = descriptor
            .parts
            .iter()
            .map(|part_descriptor| {
                let object_container = object_containers
                    .get(part_descriptor.object_container_index)
                    .expect("the object container of a view descriptor's part exists");

                ViewPart::lock(
                    object_container.as_ref(),
                    part_descriptor,
                    pending,
                    when_locked,
                )
            })
            .collect::<Result<_, _>>()?;

        Ok(Self {
            parts,
            _scope: scope,
            _try_apply_pending: TryApplyPendingOnDrop {
                pending,
                object_containers,
            },
            _component_list: PhantomData,
        })
    }

    /// The number of objects in the view.
    pub fn len(&self) -> usize {
        self.parts
            .iter()
            .map(|part| part.source.object_indices.len())
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.parts
            .iter()
            .all(|part| part.source.object_indices.is_empty())
    }

    /// The components of the object, or `None` if the object doesn't exist or lacks a component
    /// of the list.
    pub fn get(&self, index: ObjectIndex) -> Option<L::Refs<'_>> {
        let part = self
            .parts
            .iter()
            .find(|part| part.source.object_container_index == index.object_container_index)?;
        let position = part
            .source
            .object_indices
            .position_of(index.object_index_in_object_container)?;

        let (_index, components) = part.components::<L>().get(position)?;
        Some(components)
    }

    /// Iterates over the objects of the view, with their components.
    pub fn iter(&self) -> ViewIter<'_, L> {
        ViewIter {
            parts: self.parts.iter(),
            current_part: None,
        }
    }

    /// Calls `f` for each object of the view, with its components.
    pub fn for_each(&self, mut f: impl FnMut(ObjectIndex, L::Refs<'_>)) {
        for part in &self.parts {
            let components = part.components::<L>();
            for position in 0..part.source.object_indices.len() {
                if let Some((index, components)) = components.get(position) {
                    f(index, components);
                }
            }
        }
    }
}

impl<'v, L: ComponentList> IntoIterator for &'v View<'_, L> {
    type Item = (ObjectIndex, L::Refs<'v>);
    type IntoIter = ViewIter<'v, L>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The locks a view holds in one object container.
struct ViewPart<'a> {
    descriptor: &'a ViewDescriptorPart,
    source: ComponentSource<'a>,
    /// The guards of `descriptor.component_container_ids`, in that order.
    component_containers: SboVec<RecursiveRwLockReadGuard<'a, dyn Any>, 8>,
}

impl<'a> ViewPart<'a> {
    fn lock(
        object_container: &'a dyn ObjectContainer,
        descriptor: &'a ViewDescriptorPart,
        pending: &'a PendingQueue,
        when_locked: WhenLocked,
    ) -> Result<Self, WouldBlock> {
        let object_indices = read(object_container.object_indices(), when_locked)?;

        let component_containers = descriptor
            .component_container_ids
            .iter()
            .map(|id| {
                let component_container = object_container
                    .component_container(*id)
                    .expect("the component container of a view descriptor's part exists");

                read(component_container, when_locked)
            })
            .collect::<Result<_, _>>()?;

        Ok(Self {
            descriptor,
            source: ComponentSource {
                object_container_index: descriptor.object_container_index,
                object_indices,
                pending,
            },
            component_containers,
        })
    }

    /// # Panics
    ///
    /// If the part was not locked for the component list `L`.
    fn components<L: ComponentList>(&self) -> PartComponents<'_, L> {
        let mut component_containers =
            self.descriptor
                .positions_of_list_items
                .iter()
                .map(|position| {
                    (
                        self.descriptor.component_container_ids[*position],
                        &*self.component_containers[*position],
                    )
                });

        PartComponents {
            source: &self.source,
            slices: L::slices(&mut component_containers)
                .expect("a view's part holds the component containers of its component list"),
        }
    }
}

fn read<T: ?Sized>(
    lock: &RecursiveRwLock<T>,
    when_locked: WhenLocked,
) -> Result<RecursiveRwLockReadGuard<'_, T>, WouldBlock> {
    match when_locked {
        WhenLocked::Wait => Ok(lock.read()),
        WhenLocked::GiveUp => lock.try_read().ok_or(WouldBlock),
    }
}

/// The components of the list `L` of every object of one object container.
struct PartComponents<'v, L: ComponentList> {
    source: &'v ComponentSource<'v>,
    slices: L::Slices<'v>,
}

impl<'v, L: ComponentList> PartComponents<'v, L> {
    /// The object whose components are at `position` of the component containers.
    fn get(&self, position: usize) -> Option<(ObjectIndex, L::Refs<'v>)> {
        let index = ObjectIndex::new(
            self.source.object_container_index,
            self.source.object_indices.index_at(position)?,
        );

        Some((index, L::refs(self.slices, position, self.source)?))
    }
}

/// An iterator over the objects of a [`View`], with their components.
pub struct ViewIter<'v, L: ComponentList> {
    parts: std::slice::Iter<'v, ViewPart<'v>>,
    current_part: Option<(PartComponents<'v, L>, Range<usize>)>,
}

impl<'v, L: ComponentList> Iterator for ViewIter<'v, L> {
    type Item = (ObjectIndex, L::Refs<'v>);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((components, positions)) = &mut self.current_part
                && let Some(position) = positions.next()
            {
                return components.get(position);
            }

            let part = self.parts.next()?;
            self.current_part = Some((part.components(), 0..part.source.object_indices.len()));
        }
    }
}
