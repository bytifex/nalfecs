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

    let session = container.enter_blocking(&mut guard, &descriptor);
    // Every view of a task comes from its one session.
    let other_session = container.enter_blocking(&mut guard, &descriptor);
    println!(
        "{} {}",
        session.views().len(),
        other_session.views().len()
    );
}
