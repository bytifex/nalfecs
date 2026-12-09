pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let object_container = BoxContainer::new();
    let view_desc = nalfecs::ObjectContainer::view_descriptor(
        &object_container,
        &[nalfecs::ComponentAccess::mutable::<Pos>()],
    )
    .unwrap();
    let mut object_container_view =
        nalfecs::ObjectContainer::iter_views_for(&object_container, &view_desc).unwrap();

    let components: Vec<_> =
        nalfecs::object_container_iter!(<mut Pos>, &mut object_container_view).collect();
    drop(object_container_view);
    for (pos,) in components {
        pos.0 += 1;
    }
}
