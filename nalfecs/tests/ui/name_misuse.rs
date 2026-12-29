pub struct Position(pub i32);
pub struct Health(pub i32);
pub struct Armour(pub i32);

// The name of an object type is a string.
#[nalfecs::object(name = Enemy)]
pub struct Monster {
    pub position: Position,
}

// `#[name]` gives a string, a field has it once, and no two fields have one name. Every error
// is reported.
#[nalfecs::object]
pub struct Knight {
    #[name]
    pub position: Position,
    #[name = "vigour"]
    #[name = "life"]
    pub health: Health,
    #[name = "position"]
    pub armour: Armour,
}

fn main() {}
