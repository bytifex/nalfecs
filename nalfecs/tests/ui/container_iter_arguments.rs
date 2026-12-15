pub struct Pos(pub u32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::new([
        Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    let _ = nalfecs::container_iter!(<Pos>, desc, container, 1);
}
