pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let container =
        nalfecs::Container::new([Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>]);
    let index = container.deferred(|deferred| deferred.add(Bx { pos: Pos(0) })).unwrap();
    let view_desc = container.view_descriptor(&[nalfecs::ComponentAccess::mutable::<Pos>()]);
    let mut view = container.lock_view(&view_desc);

    let (first,) = nalfecs::container_get!(<mut Pos>, &mut view, index).unwrap();
    let (second,) = nalfecs::container_get!(<mut Pos>, &mut view, index).unwrap();
    first.0 += second.0;
}
