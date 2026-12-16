//! `ObjectContainerView::split` hands written components out as
//! `ComponentContainerMut`, which only reads: writing goes through the
//! splitter's `untracked` (which rejects change-tracked components) or
//! `tracked` (which records the change).

pub struct Pos(pub f32);

#[nalfecs::object]
pub struct Ball {
    #[track_changes]
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::builder().with::<Ball>().build();
    let desc = container.view_descriptor(nalfecs::type_descriptors!(<track mut Pos>));
    container.write(&desc, |view| {
        for part in view.object_container_views_mut() {
            let (_, (positions, ())) = part.split();
            // It derefs to the container only for reading.
            let _: &mut nalfecs::ComponentContainer<Pos> = &mut *positions;
        }
    });
}
