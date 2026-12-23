pub struct Position(pub i32);

// The object attribute takes no name for a container.
#[nalfecs::object(container_name = "RockContainer")]
pub struct Rock {
    pub position: Position,
}

fn main() {}
