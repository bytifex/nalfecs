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

    let rock = container
        .add_blocking(
            &mut guard,
            Rock {
                position: Position(1),
            },
        )
        .unwrap();

    let session = container.enter_blocking(&mut guard, &descriptor);
    // It would overtake what waits in the guard until the session ends.
    // `Session::remove_later` is the call to use here.
    container.remove_later(&guard, rock);
    println!("{}", session.views().len());
}
