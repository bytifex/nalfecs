pub struct Position(pub i32);

#[nalfecs::object]
pub struct Rock {
    pub position: Position,
}

#[tokio::main]
async fn main() {
    let container = nalfecs::Container::builder()
        .with_container_of::<Rock>()
        .build();

    // A task that is spawned like this may go on, after an `await`, on another thread.
    tokio::spawn(async move {
        let descriptor = container.view_descriptor(nalfecs::component_types!(Position));
        let view = container.view(&descriptor);
        tokio::task::yield_now().await;
        println!("{}", view.len());
    });
}
