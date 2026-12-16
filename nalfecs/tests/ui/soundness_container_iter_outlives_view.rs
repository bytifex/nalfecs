// Components written in place cannot leave `Container::write`, and the
// handles of a read view cannot outlive it.

pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let container =
        nalfecs::Container::new([Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>]);
    let writing = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos>));
    let components: Vec<_> =
        container.write(&writing, |view| nalfecs::container_iter!(<mut Pos>, view).collect());
    for (_object, pos) in components {
        pos.0 += 1;
    }

    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    let mut view = container.lock_view(&reading);
    let handles: Vec<_> = nalfecs::container_iter!(<Pos>, &mut view).collect();
    drop(view);
    for (object, pos) in handles {
        pos.set_later(Pos(0));
        object.remove_later();
    }
}
