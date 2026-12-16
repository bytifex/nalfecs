//! Change detection, for components marked `#[track_changes]`.
//!
//! Every tracked component of every object has a [`ChangeTick`]: when it last
//! changed. Ticks come from one counter per `Container`, which a view takes
//! from while it holds all its locks: when it is locked if it writes a
//! tracked component (its writes record the tick), otherwise only when its
//! tick is asked for. A writer and a reader of a component cannot hold its
//! lock at the same time, so the one that held it later always has the later
//! tick: a reader that keeps the tick of its last view sees every change made
//! after that view.

use std::{cell::Cell, ops::Deref};

use crate::{
    __private::Token,
    sync::{AtomicU64, Ordering},
};

/// A point in a [`Container`](crate::Container)'s history: when a tracked
/// component changed, or a point during a view, while it held its locks.
///
/// Keep the [`ComponentView::change_tick`](crate::ComponentView::change_tick)
/// of a view, and pass it to
/// [`ComponentView::with_since`](crate::ComponentView::with_since)
/// next time: `changed` components then only yield what changed in between.
/// The default, [`ChangeTick::START`], is before every change.
///
/// Use the tick of a view of the components you check: holding their locks,
/// it is ordered against every view writing them. A tick from a view of other
/// components could be taken while a writer of these is in progress, and
/// miss its changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChangeTick(u64);

impl ChangeTick {
    /// Before every change: everything counts as changed since then.
    pub const START: Self = Self(0);
}

/// The counter handing out [`ChangeTick`]s, one per `Container`.
#[derive(Default)]
pub struct ChangeTicks(AtomicU64);

impl ChangeTicks {
    /// A tick later than every one handed out before. Relaxed ordering is
    /// enough: if one view's locks are released before another acquires
    /// them, the lock orders the two increments.
    #[inline]
    pub fn next(&self, _token: &Token) -> ChangeTick {
        ChangeTick(self.0.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

/// The tick of a view: taken when the view is locked if it writes a tracked
/// component (its writes record it), otherwise only when first asked for.
/// Either way, the view holds its locks, which is all the tick's order
/// needs.
pub(crate) struct ViewTick<'a> {
    tick: Cell<Option<ChangeTick>>,
    change_ticks: &'a ChangeTicks,
}

impl<'a> ViewTick<'a> {
    #[inline]
    pub(crate) fn new(tick: Option<ChangeTick>, change_ticks: &'a ChangeTicks) -> Self {
        Self {
            tick: Cell::new(tick),
            change_ticks,
        }
    }

    #[inline]
    pub(crate) fn set(&self, tick: Option<ChangeTick>) {
        self.tick.set(tick);
    }

    #[inline]
    pub(crate) fn get(&self) -> ChangeTick {
        self.tick.get().unwrap_or_else(|| {
            let tick = self.change_ticks.next(&Token::new());
            self.tick.set(Some(tick));
            tick
        })
    }
}

/// A tracked component, borrowed for writing. Yielded for `track mut`
/// components (see [`container_iter!`](crate::container_iter)).
///
/// It reads like a reference (`position.0`). Writing is explicit, and
/// records the change: [`Mut::change`] for a mutable reference,
/// [`Mut::set`] to replace the value. Reading never counts as a change.
///
/// ```
/// # use nalfecs::{ChangeTick, Container};
/// # pub struct Position(pub f32);
/// # #[nalfecs::object]
/// # pub struct Ball { #[track_changes] position: Position }
/// # let container = Container::builder().with::<Ball>().build();
/// # container.add_later(Ball { position: Position(0.0) }).unwrap();
/// let movement = container.view_descriptor(nalfecs::type_descriptors!(<track mut Position>));
/// container.write(&movement, |view| {
///     for (_ball, mut position) in nalfecs::container_iter!(<track mut Position>, view) {
///         if position.0 < 0.0 {
///             position.set(Position(0.0));
///         } else {
///             position.change().0 += 1.0;
///         }
///     }
/// });
/// ```
pub struct Mut<'a, T> {
    value: &'a mut T,
    /// When the component last changed; `None` if this object type does not
    /// track it.
    changed: Option<&'a mut ChangeTick>,
    tick: ChangeTick,
}

impl<T> Mut<'_, T> {
    /// Records the change, and returns the component to change it.
    pub fn change(&mut self) -> &mut T {
        if let Some(changed) = &mut self.changed {
            **changed = self.tick;
        }
        self.value
    }

    /// Records the change, and replaces the component with `value`.
    pub fn set(&mut self, value: T) {
        *self.change() = value;
    }

    /// Replaces the component with `value`, and records the change only if
    /// the value is different: a component set to what it already was does
    /// not count as changed. Returns whether it changed.
    pub fn set_if_changed(&mut self, value: T) -> bool
    where
        T: PartialEq,
    {
        if *self.value == value {
            return false;
        }
        self.set(value);
        true
    }
}

impl<T> Deref for Mut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Mut<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.fmt(f)
    }
}

/// The components of a component container, borrowed for writing with
/// change detection: they are handed out as [`Mut`]s, which record the
/// changes made through them.
pub struct TrackedComponents<'a, T> {
    components: &'a mut [T],
    changed: Option<&'a mut [ChangeTick]>,
    tick: ChangeTick,
}

impl<'a, T> TrackedComponents<'a, T> {
    pub(crate) fn new(
        components: &'a mut [T],
        changed: Option<&'a mut [ChangeTick]>,
        tick: ChangeTick,
    ) -> Self {
        Self {
            components,
            changed,
            tick,
        }
    }

    /// The number of components, which is the number of objects.
    pub fn len(&self) -> usize {
        self.components.len()
    }

    /// Whether there are no objects.
    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    /// Records every component as changed, and returns them all.
    pub(crate) fn into_all_changed(self) -> &'a mut [T] {
        if let Some(changed) = self.changed {
            changed.fill(self.tick);
        }
        self.components
    }

    /// The component at `position` (see
    /// [`ObjectContainerView::position_of`](crate::ObjectContainerView::position_of)).
    pub fn get_mut(self, position: usize) -> Option<Mut<'a, T>> {
        Some(Mut {
            value: self.components.get_mut(position)?,
            changed: self.changed.map(|changed| &mut changed[position]),
            tick: self.tick,
        })
    }
}

impl<'a, T> IntoIterator for TrackedComponents<'a, T> {
    type Item = Mut<'a, T>;
    type IntoIter = TrackedIterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        TrackedIterMut {
            components: self.components.iter_mut(),
            changed: self.changed.map(|changed| changed.iter_mut()),
            tick: self.tick,
        }
    }
}

/// Iterates the [`Mut`]s of [`TrackedComponents`].
pub struct TrackedIterMut<'a, T> {
    components: std::slice::IterMut<'a, T>,
    changed: Option<std::slice::IterMut<'a, ChangeTick>>,
    tick: ChangeTick,
}

impl<'a, T> Iterator for TrackedIterMut<'a, T> {
    type Item = Mut<'a, T>;

    fn next(&mut self) -> Option<Self::Item> {
        let value = self.components.next()?;
        let changed = self
            .changed
            .as_mut()
            .map(|changed| changed.next().expect("a tick for every tracked component"));
        Some(Mut {
            value,
            changed,
            tick: self.tick,
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.components.size_hint()
    }
}

impl<T> ExactSizeIterator for TrackedIterMut<'_, T> {}

#[cfg(test)]
mod tests {
    use crate::{Container, ObjectContainer, type_descriptors};

    pub struct Pos;

    #[nalfecs::object(container_name = "BallContainer")]
    pub struct Ball {
        #[track_changes]
        pos: Pos,
    }

    fn container() -> Container {
        Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>])
    }

    /// Views that do not write a tracked component take no tick unless asked,
    /// so they never touch the shared counter.
    #[test]
    fn views_take_a_tick_only_when_they_need_one() {
        let container = container();
        let read = container.view_descriptor(type_descriptors!(<Pos>));

        let first = container.lock_view(&read).change_tick();
        for _ in 0..5 {
            drop(container.lock_view(&read));
        }
        let second = container.lock_view(&read).change_tick();
        assert_eq!(second.0, first.0 + 1, "the views in between took no tick");

        // A view writing a tracked component takes its tick when locked, even
        // if nobody asks for it.
        let write = container.view_descriptor(type_descriptors!(<track mut Pos>));
        container.write(&write, |_| {});
        let third = container.lock_view(&read).change_tick();
        assert_eq!(third.0, second.0 + 2);
    }
}
