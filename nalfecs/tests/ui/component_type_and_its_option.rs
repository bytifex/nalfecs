#[allow(dead_code)]
pub struct Color(pub u8);

// A list entry `Option<Color>` could mean either field.
#[nalfecs::object(container_name = "ChameleonContainer")]
pub struct Chameleon {
    pub skin: Color,
    pub mood: Option<Color>,
}

fn main() {}
