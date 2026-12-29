//! Stores game objects as structures of arrays, and gives typed access to their components
//! from several threads.
//!
//! - **Objects and components.** A struct marked [`#[nalfecs::object]`](macro@object) is an
//!   object type, and each of its fields is a component. A [`Container`] stores the objects of
//!   the object types it was built with, the components of each field in an array of their own.
//! - **Views.** A [`ViewDescriptor`](struct@ViewDescriptor) is created for a list of component
//!   types. A [`View`] taken with it reads those components of every object that has all of
//!   them, whatever its object type is.
//! - **Sessions.** A [`TaskGuard`] stands for one task or thread. The task reads in a
//!   [`Session`] of its guard, which keeps what it reads locked until it ends.
//! - **Changes.** A change is queued and applied later:
//!   [`update_later`](ComponentRef::update_later) on a component of a view, and the calls of
//!   [`Session`] and [`Container`] that end in `_later`.
//!   [`Container::apply_pending_blocking`] applies what is queued. Outside a session, calls
//!   such as [`Container::add_blocking`] write at once.
//! - **Waiting.** A call that can wait for a lock has a name that ends in `_blocking`.
//! - **Change tracking.** A field marked `#[tracked]` records when its components change,
//!   which [`ComponentRef::change`] reads.
//! - **Saving.** With the `serde` feature, `Container::objects_to_save_blocking` gives the
//!   objects of a list of object types as a value that serde can serialize, and
//!   `Container::load_blocking` stores what serde has deserialized of them, each object with
//!   the index it had. An [`ObjectIndex`] can be serialized and deserialized too.
//!
//! ```
//! use nalfecs::{Container, TaskGuard, component_types, components};
//!
//! pub struct Position(pub f32);
//! pub struct Velocity(pub f32);
//!
//! #[nalfecs::object]
//! pub struct Bullet {
//!     position: Position,
//!     velocity: Velocity,
//! }
//!
//! let container = Container::builder().with_container_of::<Bullet>().build();
//! let mut guard = TaskGuard::new();
//! let bullet = Bullet { position: Position(1.0), velocity: Velocity(2.0) };
//! container.add_blocking(&mut guard, bullet).expect("the container stores bullets");
//!
//! let moving = container.view_descriptor(component_types!(Position, Velocity));
//! {
//!     let session = container.enter_blocking(&mut guard, &moving);
//!     session.views().for_each(|_index, components!(position, velocity)| {
//!         let moved = position.0 + velocity.0;
//!         position.update_later(move |position| position.0 = moved);
//!     });
//! }
//! container.apply_pending_blocking(&mut guard);
//!
//! let session = container.enter_blocking(&mut guard, &moving);
//! let sum: f32 = session.views().sum(|_index, components!(position, _velocity)| position.0);
//! assert_eq!(sum, 3.0);
//! ```

mod add_object;
mod apply_scope;
mod bulk_update;
mod change;
mod chunks;
mod chunks_mut;
mod component_container;
mod component_containers;
mod component_list;
mod component_mut;
mod component_ref;
mod container;
mod container_builder;
mod dyn_vec;
mod has_component;
#[cfg(feature = "serde")]
mod loading;
mod object;
mod object_container;
mod object_container_index;
mod object_index;
mod object_index_in_object_container;
mod object_type_not_stored;
#[cfg(feature = "serde")]
mod object_types;
mod pending;
mod removals;
#[cfg(feature = "serde")]
mod saving;
mod session;
mod task_guard;
mod tick;
mod unknown_object_type;
mod update_component;
mod view;
mod view_descriptor;
mod view_descriptors;
mod would_block;

pub use change::Change;
pub use chunks::{Chunk, Chunks};
pub use chunks_mut::{ChunkMut, ChunksMut};
pub use component_container::{ComponentContainer, ComponentContainerId};
pub use component_containers::ComponentContainers;
pub use component_list::{ComponentList, ComponentListItem, ComponentTypes, Required};
pub use component_mut::ComponentMut;
pub use component_ref::ComponentRef;
pub use container::*;
pub use container_builder::ContainerBuilder;
pub use has_component::{Covers, HasComponent};
#[cfg(feature = "serde")]
pub use loading::{LoadError, LoadedComponentContainers, LoadedObjectTypes, LoadedObjects};
pub use nalfecs_macros::*;
pub use object::*;
pub use object_container_index::*;
pub use object_index::*;
pub use object_index_in_object_container::*;
pub use object_type_not_stored::ObjectTypeNotStored;
#[cfg(feature = "serde")]
pub use object_types::ObjectTypeList;
pub use removals::{ObjectRemovals, RemovedComponents, RemovedObject, ViewRemovals};
#[cfg(feature = "serde")]
pub use saving::{ObjectsToSave, SavedComponentContainers, SavedObjectTypes};
pub use session::Session;
pub use task_guard::TaskGuard;
pub use unknown_object_type::UnknownObjectType;
pub use view::{View, ViewObjectType, ViewObjectTypeIter, ViewObjectTypes};
pub use view_descriptor::{ViewDescriptor, ViewDescriptorOn};
pub use view_descriptors::ViewDescriptors;
pub use would_block::WouldBlock;

pub use bytifex_utils;
pub use parking_lot;
