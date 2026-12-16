// The views of `Container::write` are released when its closure returns:
// they cannot be kept.

pub struct Pos(pub f32);

#[nalfecs::object]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::builder().with::<Ball>().build();
    let writing = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos>));
    let mut kept = None;
    container.write(&writing, |view| kept = Some(view));
    let _ = container.write(&writing, |view| view);
}
