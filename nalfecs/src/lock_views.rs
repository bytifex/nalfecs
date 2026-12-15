//! Locking several views at once: [`Container::lock_views`].

use crate::{
    ComponentView, ComponentViewDescriptor, Container,
    component_list::AccessList,
    lock_tracking::{ViewAcquisition, assert_can_block_on_locks},
};

mod sealed {
    pub trait Sealed {}
}

/// The view descriptors [`Container::lock_views`] locks together: a tuple
/// of two or three references to view descriptors. Their views are a tuple
/// in the same order.
pub trait ViewDescriptors: sealed::Sealed {
    /// The views of the descriptors, in the same order.
    type Views<'c>;

    #[doc(hidden)]
    fn lock(self, container: &Container) -> Self::Views<'_>;
}

macro_rules! view_descriptor_tuples {
    ($($list:ident $desc:ident $parts:ident),+) => {
        impl<'d, $($list: AccessList),+> sealed::Sealed for ($(&'d ComponentViewDescriptor<$list>,)+) {}

        impl<'d, $($list: AccessList),+> ViewDescriptors for ($(&'d ComponentViewDescriptor<$list>,)+) {
            type Views<'c> = ($(ComponentView<'c, $list>,)+);

            #[track_caller]
            fn lock(self, container: &Container) -> Self::Views<'_> {
                let ($($desc,)+) = self;
                // A descriptor made by another container lists its object
                // containers: worked out again for this one.
                $(
                    let $parts = container.view_descriptor_if_foreign($desc);
                    let $desc = $parts.as_ref().unwrap_or($desc);
                )+
                let [$($parts,)+] =
                    container.lock_parts_of_views([$(&$desc.view_descriptors[..],)+]);
                ($(container.view_of_parts($parts, $desc),)+)
            }
        }
    };
}

view_descriptor_tuples!(A a parts_a, B b parts_b);
view_descriptor_tuples!(A a parts_a, B b parts_b, C c parts_c);

impl Container {
    /// Locks the views of two or three view descriptors at once: a thread
    /// can hold only one view otherwise (see [`Container`]'s locking notes),
    /// but often needs two, such as iterating one object type while looking
    /// up objects of another. Their locks are taken together, in the order
    /// single views take theirs, so this cannot deadlock either. Returns the
    /// views in the order of the descriptors.
    ///
    /// The views must cover different object types: two views of the same
    /// object type would both lock it, and a thread locking a lock twice
    /// can deadlock. Views of different object types may name the same
    /// component types, like `Position` here: those are different
    /// components.
    ///
    /// ```
    /// # use nalfecs::{Container, ObjectContainer, ObjectIndex};
    /// pub struct Position(pub f32);
    /// pub struct Health(pub i32);
    /// pub struct Target(pub ObjectIndex);
    ///
    /// #[nalfecs::object(container_name = "EnemyContainer")]
    /// pub struct Enemy { position: Position, health: Health }
    ///
    /// #[nalfecs::object(container_name = "ArrowContainer")]
    /// pub struct Arrow { position: Position, target: Target }
    ///
    /// let container = Container::new([
    ///     Box::new(EnemyContainer::new()) as Box<dyn ObjectContainer>,
    ///     Box::new(ArrowContainer::new()) as Box<dyn ObjectContainer>,
    /// ]);
    /// container.deferred(|deferred| {
    ///     let enemy = deferred.add(Enemy { position: Position(5.0), health: Health(10) }).unwrap();
    ///     let _ = deferred.add(Arrow { position: Position(5.0), target: Target(enemy) }).unwrap();
    /// });
    ///
    /// let arrows = container.view_descriptor(nalfecs::type_descriptors!(<Position, Target>));
    /// let enemies = container.view_descriptor(nalfecs::type_descriptors!(<Position, mut Health>));
    /// // Iterating the arrows while looking up their targets.
    /// let (mut arrows, mut enemies) = container.lock_views((&arrows, &enemies));
    /// for (_arrow, position, target) in nalfecs::container_iter!(<Position, Target>, &mut arrows) {
    ///     if let Some((enemy_position, health)) =
    ///         nalfecs::container_get!(<Position, mut Health>, &mut enemies, target.0)
    ///     {
    ///         if enemy_position.0 == position.0 {
    ///             health.0 -= 3;
    ///         }
    ///     }
    /// }
    /// # drop((arrows, enemies));
    /// # assert_eq!(container.component_iter::<Health, _>(|healths| healths.map(|h| h.0).sum::<i32>()), 7);
    /// ```
    ///
    /// # Panics
    ///
    /// - If this thread already holds a view.
    /// - If two of the views cover the same object type.
    /// - If the destructor of a component removed by a committed operation
    ///   panics.
    #[track_caller]
    #[must_use]
    pub fn lock_views<D: ViewDescriptors>(&self, view_descs: D) -> D::Views<'_> {
        assert_can_block_on_locks("locking component views");
        let _acquisition = ViewAcquisition::start();
        view_descs.lock(self)
    }
}
