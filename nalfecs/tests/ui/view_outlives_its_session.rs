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

    // The session ends at the end of this statement, and releases its locks.
    let view = container.enter_blocking(&mut guard, &descriptor).views();
    println!("{}", view.len());
}
