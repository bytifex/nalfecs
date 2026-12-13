pub struct Pos(pub u32);
pub struct Vel(pub u32);

fn main() {
    let _ = nalfecs::type_descriptors!(<Pos);
    let _ = nalfecs::type_descriptors!(<Pos Vel>);
}
