mod objects {
    pub struct Pos(pub u64);

    // Private to `objects`, so its container is too.
    #[nalfecs::object(container_name = "SecretContainer")]
    struct Secret {
        pos: Pos,
    }
}

fn main() {
    let _ = objects::SecretContainer::new();
}
