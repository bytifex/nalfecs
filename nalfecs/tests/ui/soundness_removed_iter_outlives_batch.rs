// The components `removed_iter!` yields borrow the batch: they cannot
// outlive it.

pub struct Pos(pub i32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    pos: Pos,
}

fn main() {
    let container = nalfecs::Container::new([
        Box::new(BallContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let removals =
        container.subscribe_to_removals(&container.view_descriptor(nalfecs::type_descriptors!(<Pos>)));
    let positions: Vec<&Pos> = {
        let removed = removals.drain();
        nalfecs::removed_iter!(<Pos>, &removed)
            .map(|(_index, pos)| pos)
            .collect()
    };
    drop(positions);
}
