use std::any::{TypeId, type_name};

use crate::{
    Container, Object,
    object_container::{ObjectContainer, ObjectContainerOf},
};

/// Builds a [`Container`] that stores the object types given to
/// [`with_container_of`](Self::with_container_of).
///
/// ```
/// # pub struct Position(pub f32);
/// #[nalfecs::object]
/// pub struct Ball {
///     position: Position,
/// }
///
/// let container = nalfecs::Container::builder().with_container_of::<Ball>().build();
/// let mut guard = nalfecs::ContainerGuard::new();
/// let ball = container.try_add(&mut guard, Ball { position: Position(0.0) });
/// assert!(ball.is_ok());
/// ```
#[derive(Default)]
pub struct ContainerBuilder {
    /// One object container per object type, each with the type of the object container.
    object_containers: Vec<(TypeId, Box<dyn ObjectContainer>)>,
}

impl ContainerBuilder {
    /// Makes the container store objects of type `T`.
    ///
    /// # Panics
    ///
    /// If `T` was given to this builder before.
    #[track_caller]
    pub fn with_container_of<T: Object>(mut self) -> Self {
        let object_container_type = TypeId::of::<ObjectContainerOf<T>>();
        assert!(
            self.object_containers
                .iter()
                .all(|(given_type, _object_container)| *given_type != object_container_type),
            "the object type `{}` was given to the container builder twice",
            type_name::<T>()
        );

        self.object_containers.push((
            object_container_type,
            Box::<ObjectContainerOf<T>>::default(),
        ));
        self
    }

    pub fn build(self) -> Container {
        Container::new(
            self.object_containers
                .into_iter()
                .map(|(_object_container_type, object_container)| object_container)
                .collect(),
        )
    }
}
