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

    let components: Vec<_> = nalfecs::container_iter!(<mut Pos>, &mut view).collect();
    drop(view);
    for (_index, pos) in components {
        pos.0 += 1;
    }
}
