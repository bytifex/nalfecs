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
    let view = session.view(&descriptor);
    // It would wait for the view to end, forever. `Session::try_add_later` is the call to use
    // here.
    let _ = container.try_add(
        &mut guard,
        Rock {
            position: Position(1),
        },
    );
    println!("{}", view.len());
}
