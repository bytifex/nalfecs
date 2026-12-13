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
    let _ = container.add(Bx { pos: Pos(0) });
    let object_container = container.get_object_container_for::<Bx>().unwrap();
    let _ = object_container.add(Bx { pos: Pos(1) });
}
