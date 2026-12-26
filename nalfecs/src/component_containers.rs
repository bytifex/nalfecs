use std::any::{Any, TypeId};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{ComponentContainer, ComponentContainerId, tick::Tick};

/// The component containers of one object type, as nested pairs: `()` is none, and
/// `(ComponentContainer<Head>, Tail)` is the component container of `Head` followed by the
/// component containers `Tail`.
///
/// The id of a component container is its place in this list, counted from 0. Every component
/// container holds the components of the same objects, in the same order.
pub trait ComponentContainers: sealed::Sealed + Default + Send + Sync + 'static {
    /// The components of one object, nested like the component containers.
    type Components;

    /// The id of the component container of `component_type`, if `first_id` is the id of the
    /// first component container of this list.
    #[doc(hidden)]
    fn id_of(
        component_type: TypeId,
        first_id: ComponentContainerId,
    ) -> Option<ComponentContainerId>;

    /// The component container with the given id, which is a `ComponentContainer<T>`.
    #[doc(hidden)]
    fn get(&self, id: ComponentContainerId) -> Option<&dyn Any>;

    /// The component container with the given id, which is a `ComponentContainer<T>`.
    #[doc(hidden)]
    fn get_mut(&mut self, id: ComponentContainerId) -> Option<&mut dyn Any>;

    /// Appends every component container to `all`, in the order of their ids.
    #[doc(hidden)]
    fn all_mut<'a>(&'a mut self, all: &mut SboVec<Option<&'a mut dyn Any>, 16>);

    /// Starts tracking the changes of the component container with the given id, if there is
    /// one.
    #[doc(hidden)]
    fn track(&mut self, id: ComponentContainerId);

    /// Makes room for the components of `additional` more objects.
    #[doc(hidden)]
    fn reserve(&mut self, additional: usize);

    /// Appends the components of one object, changed at `tick`.
    #[doc(hidden)]
    fn push(&mut self, components: Self::Components, tick: Tick);

    /// Takes out the components at `position`, and moves the last object's components there.
    ///
    /// # Panics
    ///
    /// If no object has its components at `position`.
    #[doc(hidden)]
    fn swap_remove(&mut self, position: usize) -> Self::Components;
}

impl ComponentContainers for () {
    type Components = ();

    fn id_of(
        _component_type: TypeId,
        _first_id: ComponentContainerId,
    ) -> Option<ComponentContainerId> {
        None
    }

    fn get(&self, _id: ComponentContainerId) -> Option<&dyn Any> {
        None
    }

    fn get_mut(&mut self, _id: ComponentContainerId) -> Option<&mut dyn Any> {
        None
    }

    fn all_mut<'a>(&'a mut self, _all: &mut SboVec<Option<&'a mut dyn Any>, 16>) {}

    fn track(&mut self, _id: ComponentContainerId) {}

    fn reserve(&mut self, _additional: usize) {}

    fn push(&mut self, _components: Self::Components, _tick: Tick) {}

    fn swap_remove(&mut self, _position: usize) -> Self::Components {}
}

impl<Head, Tail> ComponentContainers for (ComponentContainer<Head>, Tail)
where
    Head: Send + Sync + 'static,
    Tail: ComponentContainers,
{
    type Components = (Head, Tail::Components);

    fn id_of(
        component_type: TypeId,
        first_id: ComponentContainerId,
    ) -> Option<ComponentContainerId> {
        if component_type == TypeId::of::<Head>() {
            Some(first_id)
        } else {
            Tail::id_of(component_type, first_id.checked_add(1)?)
        }
    }

    fn get(&self, id: ComponentContainerId) -> Option<&dyn Any> {
        match id.checked_sub(1) {
            None => Some(&self.0),
            Some(id_in_tail) => self.1.get(id_in_tail),
        }
    }

    fn get_mut(&mut self, id: ComponentContainerId) -> Option<&mut dyn Any> {
        match id.checked_sub(1) {
            None => Some(&mut self.0),
            Some(id_in_tail) => self.1.get_mut(id_in_tail),
        }
    }

    fn all_mut<'a>(&'a mut self, all: &mut SboVec<Option<&'a mut dyn Any>, 16>) {
        all.push(Some(&mut self.0));
        self.1.all_mut(all);
    }

    fn track(&mut self, id: ComponentContainerId) {
        match id.checked_sub(1) {
            None => self.0.track(),
            Some(id_in_tail) => self.1.track(id_in_tail),
        }
    }

    fn reserve(&mut self, additional: usize) {
        self.0.reserve(additional);
        self.1.reserve(additional);
    }

    fn push(&mut self, (head, tail): Self::Components, tick: Tick) {
        self.0.push(head, tick);
        self.1.push(tail, tick);
    }

    fn swap_remove(&mut self, position: usize) -> Self::Components {
        let head = self.0.swap_remove(position);
        (head, self.1.swap_remove(position))
    }
}

mod sealed {
    use crate::ComponentContainer;

    pub trait Sealed {}

    impl Sealed for () {}
    impl<Head, Tail: Sealed> Sealed for (ComponentContainer<Head>, Tail) {}
}
