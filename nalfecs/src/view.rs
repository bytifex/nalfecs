use std::{marker::PhantomData, ops::Range};

use bytifex_utils::containers::sbo_vec::SboVec;
use parking_lot::{RecursiveRwLock, RecursiveRwLockReadGuard};

use crate::{
    ComponentList, ObjectIndex, WouldBlock,
    component_ref::ComponentSource,
    container::ContainerShared,
    lock_scope::ViewScope,
    object_container::{ObjectContainer, ObjectIndices},
    view_descriptor::ViewDescriptorPart,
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
    container: &'a ContainerShared,
}

impl Drop for TryApplyPendingOnDrop<'_> {
    fn drop(&mut self) {
        // An operation that panics during a panic would abort the program.
        if !std::thread::panicking() {
            self.container
                .pending
                .try_apply(&self.container.object_containers, &self.container.clock);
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
    /// Locks the object containers of `parts`, which are parts of a view descriptor for the
    /// list `L` that was created for `container`.
    ///
    /// If the current thread holds no view yet, it passes the container's gate first. Before
    /// that, and when the view is dropped, it applies the container's queued operations as far
    /// as that needs no waiting.
    ///
    /// Fails only with [`WhenLocked::GiveUp`].
    ///
    /// # Panics
    ///
    /// If `parts` were not created for `container`, or if the current thread is applying
    /// queued operations.
    #[track_caller]
    pub(crate) fn lock(
        container: &'a ContainerShared,
        parts: impl Iterator<Item = &'a ViewDescriptorPart>,
        when_locked: WhenLocked,
    ) -> Result<Self, WouldBlock> {
        container
            .pending
            .try_apply(&container.object_containers, &container.clock);

        // Entered before any lock is taken, so that it panics instead of waiting.
        let scope = ViewScope::enter();
        if scope.is_outermost() {
            container.gate.pass(when_locked)?;
        }

        let parts = parts
            .map(|part_descriptor| {
                let object_container = container
                    .object_containers
                    .get(part_descriptor.object_container_index.position())
                    .expect("the object container of a view descriptor's part exists");

                ViewPart::lock(
                    object_container.as_ref(),
                    part_descriptor,
                    container,
                    when_locked,
                )
            })
            .collect::<Result<_, _>>()?;

        Ok(Self {
            parts,
            _scope: scope,
            _try_apply_pending: TryApplyPendingOnDrop { container },
            _component_list: PhantomData,
        })
    }

    /// The number of objects in the view.
    pub fn len(&self) -> usize {
        self.parts
            .iter()
            .map(|part| part.source.objects.object_indices().len())
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.parts
            .iter()
            .all(|part| part.source.objects.object_indices().is_empty())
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
            .objects
            .object_indices()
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
            for position in 0..part.source.objects.object_indices().len() {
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

/// One object container of a view, locked for reading.
struct ViewPart<'a> {
    descriptor: &'a ViewDescriptorPart,
    source: ComponentSource<'a>,
}

impl<'a> ViewPart<'a> {
    fn lock(
        object_container: &'a dyn ObjectContainer,
        descriptor: &'a ViewDescriptorPart,
        container: &'a ContainerShared,
        when_locked: WhenLocked,
    ) -> Result<Self, WouldBlock> {
        let objects = read(object_container.objects(), when_locked)?;
        // Read with the lock held, so that it covers every change made before the lock.
        let last_visit = descriptor.visit(container.clock.latest());

        Ok(Self {
            descriptor,
            source: ComponentSource {
                object_container_index: descriptor.object_container_index,
                objects,
                pending: &container.pending,
                last_visit,
            },
        })
    }

    /// # Panics
    ///
    /// If the part was not locked for the component list `L`.
    fn components<L: ComponentList>(&self) -> PartComponents<'_, L> {
        let mut component_containers = self.descriptor.component_locations.iter().map(|location| {
            let component_container = location
                .component_container_id()
                .and_then(|id| self.source.objects.component_container(id));

            (*location, component_container)
        });

        PartComponents {
            source: &self.source,
            object_indices: self.source.objects.object_indices(),
            slices: L::slices(&mut component_containers)
                .expect("a view's part stores the components of its component list"),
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
    /// The object indices of `source`, looked up once for all objects.
    object_indices: &'v ObjectIndices,
    slices: L::Slices<'v>,
}

impl<'v, L: ComponentList> PartComponents<'v, L> {
    /// The object whose components are at `position` of the component containers.
    #[inline]
    fn get(&self, position: usize) -> Option<(ObjectIndex, L::Refs<'v>)> {
        let index = ObjectIndex::new(
            self.source.object_container_index,
            self.object_indices.index_at(position)?,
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

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((components, positions)) = &mut self.current_part
                && let Some(position) = positions.next()
            {
                return components.get(position);
            }

            let part = self.parts.next()?;
            self.current_part = Some((
                part.components(),
                0..part.source.objects.object_indices().len(),
            ));
        }
    }
}
