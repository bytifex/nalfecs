/// Iterator over one component type of every object container, handed out by
/// [`Container::component_iter`](crate::Container::component_iter). Walks
/// the dense component slices one after the other.
pub type ComponentIter<'v, T> = std::iter::Flatten<std::vec::IntoIter<&'v [T]>>;

/// Like [`ComponentIter`], with mutable access, handed out by
/// [`Container::component_iter_mut`](crate::Container::component_iter_mut).
pub type ComponentIterMut<'v, T> = std::iter::Flatten<std::vec::IntoIter<&'v mut [T]>>;
