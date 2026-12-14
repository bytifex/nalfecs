pub struct Pos(pub u64);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx {
    pos: Pos,
}

fn main() {
    let object_container = &BoxContainer::new();
    let token = nalfecs::__private::Token(());
    let _ = nalfecs::ObjectContainerFor::<Bx>::pending(object_container, &token);
    let _ = nalfecs::ObjectContainer::apply_pending(
        object_container,
        &token,
        nalfecs::__private::LockMode::Wait,
        &nalfecs::__private::ChangeTicks::default(),
    );
}
