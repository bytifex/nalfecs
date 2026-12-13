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
    let mut leaked = None;
    container.deferred(|deferred| leaked = Some(deferred));
    let _ = leaked.unwrap().add(Bx { pos: Pos(0) });
}
