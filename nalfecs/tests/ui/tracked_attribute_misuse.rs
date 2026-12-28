pub struct Position(pub i32);
pub struct Health(pub i32);

// `#[tracked]` takes no arguments, and a field has it once. Both errors are reported.
#[nalfecs::object]
pub struct Monster {
    #[tracked(always)]
    pub position: Position,
    #[tracked]
    #[tracked]
    pub health: Health,
}

fn main() {}
