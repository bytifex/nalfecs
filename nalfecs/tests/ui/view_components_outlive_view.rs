pub struct Position(pub i32);

#[nalfecs::object(container_name = "RockContainer")]
pub struct Rock {
    pub position: Position,
}

fn main() {
    let container = nalfecs::Container::new([
        Box::new(RockContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let descriptor = container.view_descriptor(nalfecs::component_types!(Position));

    // The view is dropped at the end of this statement, and its locks with it.
    let components: Vec<_> = container.view(&descriptor).iter().collect();
    println!("{}", components.len());
}
