pub struct Position(pub i32);

// An object type has no generic parameters.
#[nalfecs::object]
pub struct Crate<T> {
    pub position: Position,
    pub content: T,
}

fn main() {}
