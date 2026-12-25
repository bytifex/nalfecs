pub struct Position(pub i32);

#[nalfecs::object]
pub struct Rock {
    pub position: Position,
}

fn main() {
    let container = nalfecs::Container::builder()
        .with_container_of::<Rock>()
        .build();
    let descriptor = container.view_descriptor(nalfecs::component_types!(Position));
    let guard = nalfecs::Guard::new();

    let mut positions = Vec::new();
    // The view is dropped at the end of this statement, and its locks with it.
    container
        .view(&guard, &descriptor)
        .for_each(|_index, nalfecs::components!(position)| positions.push(position));
    println!("{}", positions.len());
}
