// `update_later` closures run later, maybe on another thread: they cannot
// hold what cannot be sent.

pub struct Pos(pub f32);

#[nalfecs::object]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::builder().with::<Ball>().build();
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    let mut view = container.lock_view(&reading);
    let not_send = std::rc::Rc::new(2.0);
    for (_, pos) in nalfecs::container_iter!(<Pos>, &mut view) {
        let not_send = not_send.clone();
        pos.update_later(move |pos| pos.0 += *not_send);
    }
}
