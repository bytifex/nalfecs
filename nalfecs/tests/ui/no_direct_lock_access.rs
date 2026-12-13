pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let object_container = BoxContainer::new();

    // The fields are visible in this module, but the locks inside are not.
    let _components = object_container.pos_container.write();
    let _objects = object_container.objects.write();

    // Views can only be made by `Container::lock_view` and friends.
    let _view = nalfecs::ObjectContainerView::new(Vec::new());
}
