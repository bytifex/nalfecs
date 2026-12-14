use crate::{ChangeTick, ObjectContainerIndex, ObjectContainerView};

/// Holds the component container locks of every object container matching a
/// [`ComponentViewDescriptor`](crate::ComponentViewDescriptor).
///
/// Created by [`Container::lock_view`](crate::Container::lock_view). The locks
/// are released when this value is dropped, and every reference obtained
/// through it borrows from it, so references can never outlive the locks.
pub struct ComponentView<'a> {
    object_container_views: Vec<ObjectContainerView<'a>>,
    number_of_components: usize,
    change_tick: ChangeTick,
    since: ChangeTick,
}

impl<'a> ComponentView<'a> {
    /// `change_tick` is taken once the view holds all its locks.
    pub(crate) fn new(
        mut object_container_views: Vec<ObjectContainerView<'a>>,
        number_of_components: usize,
        change_tick: ChangeTick,
    ) -> Self {
        for view in &mut object_container_views {
            view.set_change_tick(change_tick);
        }
        Self {
            object_container_views,
            number_of_components,
            change_tick,
            since: ChangeTick::START,
        }
    }

    /// When this view was locked: changes made through it are recorded
    /// with this tick. Keep it, and pass it to
    /// [`ComponentView::with_since`] next time to see only the
    /// changes made after this view.
    pub fn change_tick(&self) -> ChangeTick {
        self.change_tick
    }

    /// Makes the `changed` components of the macros (like `changed A` in
    /// [`container_iter!`](crate::container_iter)) yield only the objects
    /// whose component changed after `since`, and `added` only the objects
    /// added after it. Without it, they yield every object (it is
    /// [`ChangeTick::START`]).
    ///
    /// Pass the [`ComponentView::change_tick`] of an earlier view of the same
    /// components: holding their locks, it is ordered against every view that
    /// writes them, so no change is missed.
    pub fn with_since(mut self, since: ChangeTick) -> Self {
        for view in &mut self.object_container_views {
            view.set_since(since);
        }
        self.since = since;
        self
    }

    /// The tick `changed` and `added` entries compare against: they select
    /// what changed, or was added, after it.
    /// See [`ComponentView::with_since`].
    pub fn since(&self) -> ChangeTick {
        self.since
    }

    /// The number of component types the view was made for.
    pub fn number_of_components(&self) -> usize {
        self.number_of_components
    }

    /// The view's part in each object type that has all its components.
    pub fn object_container_views_mut(
        &mut self,
    ) -> std::slice::IterMut<'_, ObjectContainerView<'a>> {
        self.object_container_views.iter_mut()
    }

    /// The view's part in one object type, if it has all the components.
    pub fn object_container_view_mut(
        &mut self,
        object_container_index: ObjectContainerIndex,
    ) -> Option<&mut ObjectContainerView<'a>> {
        self.object_container_views
            .iter_mut()
            .find(|view| view.object_container_index() == object_container_index)
    }
}
