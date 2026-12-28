use std::{
    marker::PhantomData,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use bytifex_utils::containers::sbo_vec::SboVec;

use crate::{
    ComponentContainerId, ComponentList, Covers, Object, ObjectContainerIndex, ObjectTypeNotStored,
    container::ContainerShared, object_container::ObjectContainer, tick::Tick,
};

/// The object containers of a `Container` that the list `L` covers, and where they store its
/// components.
///
/// Creating it looks the component types up once, so that views created from it don't have to.
///
/// It also remembers when a view was last taken with it, which is what
/// [`ComponentRef::change`](crate::ComponentRef::change) compares against. A clone starts with
/// the same memory and then keeps its own.
pub struct ViewDescriptor<L> {
    pub(crate) container: Arc<ContainerShared>,
    pub(crate) parts: SboVec<ViewDescriptorPart, 8>,
    _component_list: PhantomData<fn() -> L>,
}

impl<L: ComponentList> ViewDescriptor<L> {
    pub(crate) fn new(container: &Arc<ContainerShared>) -> Self {
        let parts = container
            .object_containers
            .iter()
            .enumerate()
            .filter_map(|(position, object_container)| {
                ViewDescriptorPart::new::<L>(
                    ObjectContainerIndex::new(position),
                    object_container.as_ref(),
                )
            })
            .collect();

        Self {
            container: Arc::clone(container),
            parts,
            _component_list: PhantomData,
        }
    }

    /// The descriptor for a view of the objects of type `T` only, to enter a session with in
    /// the place of the descriptor.
    ///
    /// It compiles only if `T` has every component that the list requires. It fails if the
    /// container wasn't built to store objects of type `T`.
    ///
    /// The view hands out the index of each object as an `ObjectIndex<T>`.
    ///
    /// ```
    /// # use nalfecs::{Container, TaskGuard, component_types};
    /// # pub struct Position(pub f32);
    /// # #[nalfecs::object]
    /// # pub struct Ship { position: Position }
    /// # #[nalfecs::object]
    /// # pub struct Rock { position: Position }
    /// # let container = Container::builder()
    /// #     .with_container_of::<Ship>()
    /// #     .with_container_of::<Rock>()
    /// #     .build();
    /// # let mut guard = TaskGuard::new();
    /// # container.add_blocking(&mut guard, Ship { position: Position(1.0) }).unwrap();
    /// # container.add_blocking(&mut guard, Rock { position: Position(2.0) }).unwrap();
    /// let positions = container.view_descriptor(component_types!(Position));
    ///
    /// let session = container.enter_blocking(&mut guard, positions.on::<Ship>()?);
    /// assert_eq!(session.views().len(), 1);
    /// # Ok::<(), nalfecs::ObjectTypeNotStored>(())
    /// ```
    pub fn on<T: Object>(&self) -> Result<ViewDescriptorOn<'_, L, T>, ObjectTypeNotStored>
    where
        L: Covers<T>,
    {
        match self.container.object_container_index_of::<T>() {
            Some(object_container_index) => Ok(ViewDescriptorOn {
                descriptor: self,
                object_container_index,
                _object_type: PhantomData,
            }),
            None => Err(ObjectTypeNotStored::of::<T>()),
        }
    }
}

/// A [`ViewDescriptor`] for the objects of one object type only: see [`ViewDescriptor::on`].
pub struct ViewDescriptorOn<'d, L, T> {
    pub(crate) descriptor: &'d ViewDescriptor<L>,
    object_container_index: ObjectContainerIndex,
    _object_type: PhantomData<fn() -> T>,
}

impl<'d, L, T> ViewDescriptorOn<'d, L, T> {
    /// The part of the descriptor that is about the object type, as a slice of that one part.
    pub(crate) fn parts(&self) -> &'d [ViewDescriptorPart] {
        let parts: &'d [ViewDescriptorPart] = &self.descriptor.parts;
        let position = parts
            .iter()
            .position(|part| part.object_container_index == self.object_container_index);

        match position {
            Some(position) => &parts[position..=position],
            None => &[],
        }
    }
}

impl<L, T> Clone for ViewDescriptorOn<'_, L, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L, T> Copy for ViewDescriptorOn<'_, L, T> {}

impl<L> Clone for ViewDescriptor<L> {
    fn clone(&self) -> Self {
        Self {
            container: Arc::clone(&self.container),
            parts: self.parts.clone(),
            _component_list: PhantomData,
        }
    }
}

/// Where one object container stores the components of a list.
pub struct ViewDescriptorPart {
    pub(crate) object_container_index: ObjectContainerIndex,
    /// The id of the component container of each entry of the list, in list order.
    pub(crate) component_container_ids: SboVec<ComponentContainerId, 8>,
    /// The tick of the latest round of changes that the last view of this part could see.
    last_visit: AtomicU64,
}

impl Clone for ViewDescriptorPart {
    fn clone(&self) -> Self {
        Self {
            object_container_index: self.object_container_index,
            component_container_ids: self.component_container_ids.clone(),
            last_visit: AtomicU64::new(self.last_visit.load(Ordering::Relaxed)),
        }
    }
}

impl ViewDescriptorPart {
    /// Returns `None` if the list `L` doesn't cover `object_container`.
    fn new<L: ComponentList>(
        object_container_index: ObjectContainerIndex,
        object_container: &dyn ObjectContainer,
    ) -> Option<Self> {
        let mut component_container_ids = SboVec::new();
        L::component_container_ids(
            &mut |component_type| object_container.component_container_id(component_type),
            &mut component_container_ids,
        )?;

        Some(Self {
            object_container_index,
            component_container_ids,
            last_visit: AtomicU64::new(0),
        })
    }

    /// Records that a view of this part can see the changes up to `latest`, and returns what
    /// the view before it could see.
    ///
    /// Two threads that take views of one descriptor at the same time may both get the older
    /// value. A descriptor stands for one visitor, so that is not guarded against.
    // Marked `#[inline]` because it is not generic: without the mark it may stay a call from
    // code that is built in another crate.
    #[inline]
    pub(crate) fn visit(&self, latest: Tick) -> Tick {
        let last_visit = self.last_visit.load(Ordering::Relaxed);
        self.last_visit.store(latest, Ordering::Relaxed);

        last_visit
    }
}

/// The type of a [`ViewDescriptor`](struct@crate::ViewDescriptor) for a list of component
/// types, for the places where the type has to be written, such as a field.
///
/// It takes what [`component_types!`](crate::component_types) takes:
/// `ViewDescriptor![Position, Health]` is the type
/// `ViewDescriptor<ComponentList![Position, Health]>`.
///
/// Written out like that, the type is deeply nested, and clippy's `type_complexity` lint
/// reports it. It doesn't report a type that this macro names as a whole. It still does where
/// the macro is inside another type, as in `&ViewDescriptor![..]` or
/// `Option<ViewDescriptor![..]>`: name the type with a type alias there.
///
/// ```
/// # pub struct Position(pub f32);
/// # pub struct Color(pub u8);
/// use nalfecs::{Container, ViewDescriptor, component_types};
///
/// struct Renderer {
///     drawable: ViewDescriptor![Position, Option<Color>],
/// }
///
/// let container = Container::builder().build();
/// let renderer = Renderer {
///     drawable: container.view_descriptor(component_types!(Position, Option<Color>)),
/// };
/// # let _ = renderer.drawable;
/// ```
#[macro_export]
macro_rules! ViewDescriptor {
    ($($component_types:tt)*) => {
        $crate::ViewDescriptor<$crate::ComponentList![$($component_types)*]>
    };
}
