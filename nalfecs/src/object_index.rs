use crate::{ObjectContainerIndex, ObjectIndexInObjectContainer};

#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjectIndex {
    pub(crate) object_container_index: ObjectContainerIndex,
    pub(crate) object_index_in_object_container: ObjectIndexInObjectContainer,
}

impl ObjectIndex {
    #[doc(hidden)]
    pub fn new(
        object_container_index: ObjectContainerIndex,
        object_index_in_object_container: ObjectIndexInObjectContainer,
    ) -> Self {
        Self {
            object_container_index,
            object_index_in_object_container,
        }
    }

    pub fn object_container_index(&self) -> ObjectContainerIndex {
        self.object_container_index
    }

    pub fn object_index_in_object_container(&self) -> ObjectIndexInObjectContainer {
        self.object_index_in_object_container
    }
}
