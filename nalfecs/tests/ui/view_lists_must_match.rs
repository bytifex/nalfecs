// A macro's component list must be the view's: the view's type carries it.

pub struct Pos(pub u32);
pub struct Vel(pub u32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    pos: Pos,
    vel: Vel,
}

fn main() {
    let container = nalfecs::Container::new([
        Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let ball = container.add_later(Ball { pos: Pos(0), vel: Vel(0) }).unwrap();
    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<mut Pos, ?Vel>));
    container.write(&view_desc, |view| {
        // Reads what the view writes.
        for _ in nalfecs::container_iter!(<Pos, ?Vel>, view) {}
        // Requires what the view has as optional.
        let _ = nalfecs::container_get!(<mut Pos, Vel>, view, ball);
        // Another order.
        for part in view.object_container_views_mut() {
            for _ in nalfecs::object_container_iter!(<?Vel, mut Pos>, part) {}
        }
        // One component less.
        for _ in nalfecs::container_iter!(<mut Pos>, view) {}
    });

    // A read view, read with another list.
    let reading = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    let mut view = container.lock_view(&reading);
    for _ in nalfecs::container_iter!(<Vel>, &mut view) {}
}
