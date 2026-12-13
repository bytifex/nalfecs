pub struct Pos(pub u64);

#[nalfecs::object(container_name = "Box Container")]
pub struct WithSpace {
    pos: Pos,
}

#[nalfecs::object(container_name = "type")]
pub struct Keyword {
    pos: Pos,
}

#[nalfecs::object(container_name = 42)]
pub struct NotAName {
    pos: Pos,
}

fn main() {}
