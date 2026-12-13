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
    let object_container = container.get_object_container_for::<Bx>().unwrap();
    let token = nalfecs::__private::Token(());
    let _ = nalfecs::ObjectContainerFor::<Bx>::add_object_deferred(object_container, &token, Bx { pos: Pos(0) });
    nalfecs::ObjectContainer::flush(object_container, &token);
}
