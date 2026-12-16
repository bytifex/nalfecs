// Views only read: a descriptor that writes (`mut`, `track mut`) is only
// accepted by `Container::write`.

pub struct Pos(pub f32);

#[nalfecs::object]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::builder().with::<Ball>().build();
    let writing = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos>));
    let _ = container.lock_view(&writing);
    let _ = container.try_lock_view(&writing);
    let _ = container.lock_view_async(&writing);
    let index = container.add_later(Ball { pos: Pos(0.0) }).unwrap();
    let _ = container.lock_view_for_object(&writing, index);
    for _ in nalfecs::container_iter!(<mut Pos>, writing, container) {}
}
