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
    // It would wait for the session to end, forever. `Session::add_later` is the call to
    // use here.
    let _ = container.add_blocking(
        &mut guard,
        Rock {
            position: Position(1),
        },
    );
    println!("{}", session.views().len());
}
