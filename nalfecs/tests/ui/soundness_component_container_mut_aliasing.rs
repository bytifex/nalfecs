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

    let first = object_container_view.component_container_mut_unchecked::<Pos>(0);
    let second = object_container_view.component_container_mut_unchecked::<Pos>(0);
    let _ = (first.len(), second.len());
}
