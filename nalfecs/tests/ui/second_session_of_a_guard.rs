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
    let mut guard = nalfecs::ContainerGuard::new();

    let session = container.enter(&mut guard);
    // Every view of a task comes from its one session.
    let other_session = container.enter(&mut guard);
    println!(
        "{} {}",
        session.view(&descriptor).len(),
        other_session.view(&descriptor).len()
    );
}
