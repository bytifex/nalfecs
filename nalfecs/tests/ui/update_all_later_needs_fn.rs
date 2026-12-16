// A bulk update's closure runs later, once per object type, maybe on another
// thread: it cannot change what it captured, nor borrow from the caller.

pub struct Pos(pub f32);

#[nalfecs::object]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::builder().with::<Ball>().build();
    let all = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos>));
    let mut count = 0;
    container.update_all_later(&all, move |(_, mut pos)| {
        pos.change().0 += 1.0;
        count += 1;
    });
    let step = 1.0;
    container.update_all_later(&all, |(_, mut pos)| pos.change().0 += step);
}
