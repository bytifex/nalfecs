use std::{any::type_name, fmt};

use crate::WouldBlock;

/// A container was asked for a view on an object type that it wasn't built to store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectTypeNotStored {
    object_type: &'static str,
}

impl ObjectTypeNotStored {
    pub(crate) fn of<T>() -> Self {
        Self {
            object_type: type_name::<T>(),
        }
    }

    /// The name of the object type, as `std::any::type_name` gives it.
    pub fn object_type(&self) -> &'static str {
        self.object_type
    }
}

impl fmt::Display for ObjectTypeNotStored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the container stores no objects of type `{}`",
            self.object_type
        )
    }
}

impl std::error::Error for ObjectTypeNotStored {}

/// Why a view on an object type could not be taken without waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TryViewOnError {
    /// The container wasn't built to store objects of the type.
    ObjectTypeNotStored(ObjectTypeNotStored),
    /// A lock could not be taken without waiting.
    WouldBlock,
}

impl fmt::Display for TryViewOnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ObjectTypeNotStored(error) => error.fmt(f),
            Self::WouldBlock => WouldBlock.fmt(f),
        }
    }
}

impl std::error::Error for TryViewOnError {}
