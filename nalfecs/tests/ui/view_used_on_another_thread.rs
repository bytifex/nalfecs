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

    let view = container.view(&descriptor);
    std::thread::scope(|scope| {
        // A view counts for the thread that took it, so only that thread can use it.
        scope.spawn(|| println!("{}", view.len()));
    });
}
