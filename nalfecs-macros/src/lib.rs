mod object;

use proc_macro::TokenStream;

/// Makes a struct an object type: a type whose values a `nalfecs::Container` stores, with one
/// component per field.
///
/// The struct itself is kept, without the `#[tracked]` and `#[name]` attributes. The attribute
/// adds an implementation of `nalfecs::Object`, and one of `nalfecs::HasComponent<C>` for the
/// type `C` of each field.
///
/// ```
/// use nalfecs::{Change, Container, TaskGuard, component_types, components};
///
/// pub struct Position(pub f32);
/// pub struct Health(pub u32);
///
/// #[nalfecs::object]
/// pub struct Monster {
///     position: Position,
///     #[tracked]
///     health: Health,
/// }
///
/// let container = Container::builder().with_container_of::<Monster>().build();
/// let mut guard = TaskGuard::new();
/// let monster = Monster { position: Position(0.0), health: Health(10) };
/// container.add_blocking(&mut guard, monster).unwrap();
///
/// let descriptor = container.view_descriptor(component_types!(Position, Health));
/// let session = container.enter_blocking(&mut guard, &descriptor);
/// session.views().for_each(|_index, components!(position, health)| {
///     assert_eq!(position.change(), Change::Untracked);
///     assert_eq!(health.change(), Change::Changed);
/// });
/// ```
///
/// # What it accepts
///
/// A struct with named fields and without generic parameters.
///
/// - Every field type must be `Send + Sync + 'static`.
/// - No two fields may have the same type, also not under two names: a component is found by
///   its type.
///
/// The generated code names the crate as `::nalfecs`, so the dependency can't be renamed.
///
/// # `#[tracked]`
///
/// On a field, without arguments, it makes the object type record when each component of that
/// field last changed.
/// `ComponentRef::change` then says `Changed` or `Unchanged` for the component, where it says
/// `Untracked` for a field without the attribute. An object type with a tracked field also
/// records when each of its objects was added, which `ComponentRef::is_added` reads from any
/// component of the object.
///
/// These count as a change of a component:
///
/// - Its object is added.
/// - An update that was queued for it is applied, whatever the update does.
/// - It is written through a `ComponentMut`: replaced with `set`, or taken as a `&mut`. Reading
///   it through a `ComponentMut` doesn't count.
///
/// The new value is not compared with the old one: writing the value that is there counts too.
///
/// Tracking costs memory for each object, and a write for each change.
///
/// # Names
///
/// An object type and each of its fields have a name, which `nalfecs` saves their objects and
/// components under. They are the names of the struct and of its fields, unless others are
/// given: `name = "..."` as an argument gives the name of the object type, and
/// `#[name = "..."]` on a field gives the name of that field.
///
/// ```
/// # pub struct Position(pub f32);
/// # pub struct Armour(pub u32);
/// // Was `Enemy` with the field `armour`, and is still saved as that.
/// #[nalfecs::object(name = "Enemy")]
/// pub struct Monster {
///     position: Position,
///     #[name = "armour"]
///     plating: Armour,
/// }
/// ```
///
/// A name can't be empty, and no two fields of a struct may have the same name.
///
/// # `debug`
///
/// `#[nalfecs::object(debug)]` prints the generated code to the standard error output when the
/// struct is compiled.
#[proc_macro_attribute]
pub fn object(args: TokenStream, input: TokenStream) -> TokenStream {
    object::expand(args.into(), input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
