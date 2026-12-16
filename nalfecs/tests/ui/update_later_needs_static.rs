// `update_later` closures run later, after the view is dropped: they cannot
// borrow from the caller.

pub struct Pos(pub f32);

#[nalfecs::object]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::builder().with::<Ball>().build();
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    let mut view = container.lock_view(&reading);
    let step = 1.0;
    for (_, pos) in nalfecs::container_iter!(<Pos>, &mut view) {
        pos.update_later(|pos| pos.0 += step);
    }
}
