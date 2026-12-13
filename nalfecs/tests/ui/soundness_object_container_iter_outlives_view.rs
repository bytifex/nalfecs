pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let container =
        nalfecs::Container::new([Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>]);
    let view_desc = container.view_descriptor(&[nalfecs::ComponentAccess::mutable::<Pos>()]);
    let mut view = container.lock_view(&view_desc);
    let object_container_view = view.object_container_views_mut().next().unwrap();

    let components: Vec<_> =
        nalfecs::object_container_iter!(<mut Pos>, object_container_view).collect();
    drop(view);
    for (pos,) in components {
        pos.0 += 1;
    }
}
