pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let container =
        nalfecs::Container::new([Box::new(BoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>]);
    let escaped: Vec<&mut Pos> = container.component_iter_mut::<Pos, _>(|iter| iter.collect());
    let _ = escaped;
}
