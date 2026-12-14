// The same component twice in a list, and a subscription to removals with
// a view descriptor that writes.

pub struct Pos(pub u32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::new([
        Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let _ = nalfecs::type_descriptors!(<mut Pos, Pos>);

    let writes = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos>));
    let _ = container.subscribe_to_removals(&writes);
}
