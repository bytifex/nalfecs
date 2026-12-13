pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn container() -> nalfecs::Container {
    nalfecs::Container::new([Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>])
}

fn main() {
    let container = container();
    let _future = container.deferred_async(async |deferred| deferred);
}
