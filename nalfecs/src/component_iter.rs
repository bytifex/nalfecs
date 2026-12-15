use crate::inline_vec::InlineVec;

/// How many object types' slices are kept without allocating: one, like the
/// parts of a view, which allocate for more object types anyway.
const INLINE_SLICES: usize = 1;

/// Iterator over one component type of every object container, handed out by
/// [`Container::component_iter`](crate::Container::component_iter). Walks
/// the dense component slices one after the other. Allocates nothing if one
/// object type has `T` components.
pub type ComponentIter<'v, T> =
    std::iter::Flatten<std::iter::Copied<std::slice::Iter<'v, &'v [T]>>>;

/// Like [`ComponentIter`], with mutable access, handed out by
/// [`Container::component_iter_mut`](crate::Container::component_iter_mut).
/// Gathers the slices in a `Vec`: one allocation per call. Without it, the
/// type would need a second lifetime (the borrow of the gathered slices).
pub type ComponentIterMut<'v, T> = std::iter::Flatten<std::vec::IntoIter<&'v mut [T]>>;

/// The slices of a [`ComponentIter`] or [`ComponentIterMut`], gathered
/// before iterating.
pub(crate) type Slices<S> = InlineVec<S, INLINE_SLICES>;
