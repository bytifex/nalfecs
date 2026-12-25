pub struct Position(pub i32);
pub struct Health(pub i32);

#[nalfecs::object]
pub struct Rock {
    pub position: Position,
}

fn main() {
    let container = nalfecs::Container::builder()
        .with_container_of::<Rock>()
        .build();
    let descriptor = container.view_descriptor(nalfecs::component_types!(Position, Health));

    // A rock has no health.
    let mut guard = nalfecs::ContainerGuard::new();
    let session = container.enter(&mut guard);
    let view = session.view_on::<Rock, _>(&descriptor).unwrap();
    println!("{}", view.len());
}
