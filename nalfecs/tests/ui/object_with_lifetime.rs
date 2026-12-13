#[nalfecs::object(container_name = "RefContainer")]
pub struct WithRef<'a> {
    value: &'a u32,
}

fn main() {}
