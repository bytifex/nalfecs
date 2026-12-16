//! What [`Container::lock_view`] locks: one view descriptor, or several
//! together.

use crate::{
    __private::LockMode,
    ComponentView, ComponentViewDescriptor, Container,
    component_list::{AccessList, ReadOnlyAccessList},
    container::needs_of,
    deadlock::{Need, merge},
    lock_async::{NotifyIfUnwinding, Task},
    lock_tracking::ViewAcquisition,
};

mod sealed {
    pub trait Sealed {}
}

/// What [`Container::lock_view`], [`Container::try_lock_view`] and
/// [`Container::lock_view_async`] lock: a reference to a view descriptor,
/// whose view they return, or a tuple of two to twelve, whose views they
/// return as a tuple in the same order.
pub trait ViewDescriptors: sealed::Sealed {
    /// The view, or the views in the order of the descriptors.
    type Views<'c>;

    /// Applies the pending operations of the object types, then locks the
    /// views. `None` only if `mode` is [`LockMode::Try`] and a lock is held.
    #[doc(hidden)]
    fn lock<'c>(
        &self,
        container: &'c Container,
        mode: LockMode<'_>,
        task: Option<&Task<'_>>,
    ) -> Option<Self::Views<'c>>;

    /// Every lock the views take, sorted.
    #[doc(hidden)]
    fn needs(&self, container: &Container) -> Vec<Need>;
}

/// [`ViewDescriptors`] that only read: what views from
/// [`Container::lock_view`](crate::Container::lock_view) are locked with.
/// Writing in place is for
/// [`Container::write`](crate::Container::write).
pub trait ReadOnlyViewDescriptors: ViewDescriptors {}

impl<L: AccessList> sealed::Sealed for &ComponentViewDescriptor<L> {}

impl<L: ReadOnlyAccessList> ReadOnlyViewDescriptors for &ComponentViewDescriptor<L> {}

impl<L: AccessList> ViewDescriptors for &ComponentViewDescriptor<L> {
    type Views<'c> = ComponentView<'c, L>;

    #[track_caller]
    fn lock<'c>(
        &self,
        container: &'c Container,
        mode: LockMode<'_>,
        task: Option<&Task<'_>>,
    ) -> Option<Self::Views<'c>> {
        container.lock_one_view(self, mode, task)
    }

    fn needs(&self, container: &Container) -> Vec<Need> {
        let foreign = container.view_descriptor_if_foreign(self);
        needs_of(foreign.as_ref().unwrap_or(self).view_descriptors.iter())
    }
}

macro_rules! view_descriptor_tuples {
    ($($list:ident $desc:ident $parts:ident),+) => {
        impl<'d, $($list: AccessList),+> sealed::Sealed for ($(&'d ComponentViewDescriptor<$list>,)+) {}

        impl<'d, $($list: ReadOnlyAccessList),+> ReadOnlyViewDescriptors for ($(&'d ComponentViewDescriptor<$list>,)+) {}

        impl<'d, $($list: AccessList),+> ViewDescriptors for ($(&'d ComponentViewDescriptor<$list>,)+) {
            type Views<'c> = ($(ComponentView<'c, $list>,)+);

            #[track_caller]
            fn lock<'c>(
                &self,
                container: &'c Container,
                mode: LockMode<'_>,
                task: Option<&Task<'_>>,
            ) -> Option<Self::Views<'c>> {
                let ($($desc,)+) = *self;
                // A descriptor made by another container lists its object
                // containers: worked out again for this one.
                $(
                    let $parts = container.view_descriptor_if_foreign($desc);
                    let $desc = $parts.as_ref().unwrap_or($desc);
                )+
                // Before any lock is taken (see `Container::apply_queues`).
                $(
                    let parts = $desc
                        .view_descriptors
                        .iter()
                        .map(|(index, desc)| (index.position, desc.mask()));
                    if !container.apply_queues(parts, !mode.is_try(), task) {
                        return None;
                    }
                )+
                // Only waiting needs it, and it checks that no view is held.
                let _acquisition = (!mode.is_try()).then(ViewAcquisition::start);
                let _unwinding = NotifyIfUnwinding(container.waiters());
                // Held until the locks are released, if the try fails (see
                // `Tries`).
                let _serial = container.waiters().tries.serialize(mode);
                let [$($parts,)+] =
                    container.lock_parts_of_views([$($desc.view_descriptors.as_slice(),)+], mode)?;
                Some(($(container.view_of_parts($parts, $desc, task),)+))
            }

            fn needs(&self, container: &Container) -> Vec<Need> {
                let ($($desc,)+) = *self;
                let mut needs = Vec::new();
                $(needs.extend($desc.needs(container));)+
                merge(needs)
            }
        }
    };
}

view_descriptor_tuples!(A a parts_a, B b parts_b);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d, E e parts_e);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d, E e parts_e, F f parts_f);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d, E e parts_e, F f parts_f, G g parts_g);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d, E e parts_e, F f parts_f, G g parts_g, H h parts_h);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d, E e parts_e, F f parts_f, G g parts_g, H h parts_h, I i parts_i);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d, E e parts_e, F f parts_f, G g parts_g, H h parts_h, I i parts_i, J j parts_j);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d, E e parts_e, F f parts_f, G g parts_g, H h parts_h, I i parts_i, J j parts_j, K k parts_k);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c, D d parts_d, E e parts_e, F f parts_f, G g parts_g, H h parts_h, I i parts_i, J j parts_j, K k parts_k, L l parts_l);
