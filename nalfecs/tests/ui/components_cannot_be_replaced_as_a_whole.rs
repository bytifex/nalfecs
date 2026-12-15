// A view writes the components, but cannot add, remove or replace them as a
// whole: that would separate them from their objects (and drop the change
// tracking of a tracked component).

pub struct Pos(pub u64);

#[nalfecs::object]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::builder().with::<Ball>().build();
    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos>));
    let mut view = container.lock_view(&view_desc);
    for part in view.object_container_views_mut() {
        let positions = part.expect_component_container_mut::<Pos>(0);
        let _ = std::mem::take(positions);

        let (split, (positions, ())) = part.split();
        std::mem::swap(split.untracked(positions), &mut nalfecs::ComponentContainer::new());
    }
}
