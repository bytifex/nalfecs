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

    // The session ends at the end of this statement, and hands over what was queued in it.
    let view = container.enter(&mut guard).view(&descriptor);
    println!("{}", view.len());
}
