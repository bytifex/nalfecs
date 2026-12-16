pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let container =
        nalfecs::Container::new([Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>]);
    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos>));
    container.write(&view_desc, |view| {
        let object_container_view = view.object_container_views_mut().next().unwrap();

        let first = object_container_view.expect_component_container_mut::<Pos>(0);
        let second = object_container_view.expect_component_container_mut::<Pos>(0);
        let _ = (first.len(), second.len());
    });
}
