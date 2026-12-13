pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let container =
        nalfecs::Container::new([Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>]);
    let object_container = container.get_object_container_for::<Bx>().unwrap();

    // The fields are visible in this module, but the locks inside are not.
    let _components = object_container.pos_container.write();
    let _objects = object_container.objects.write();

    // Views can only be made by `Container::lock_view` and friends.
    let _desc = nalfecs::ObjectContainer::view_descriptor(
        object_container,
        &[nalfecs::ComponentAccess::mutable::<Pos>()],
    );
    let _view = nalfecs::ComponentViewIterator::new(Vec::new());
}
