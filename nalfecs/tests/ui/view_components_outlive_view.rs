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
    let mut guard = nalfecs::TaskGuard::new();

    let mut positions = Vec::new();
    let session = container.enter_blocking(&mut guard, &descriptor);
    // The view is dropped at the end of this statement, and the components borrow it.
    session
        .views()
        .for_each(|_index, nalfecs::components!(position)| positions.push(position));
    println!("{}", positions.len());
}
