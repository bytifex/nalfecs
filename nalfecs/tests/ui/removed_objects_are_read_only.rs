// Removed objects can only be read, and are not in a view: `mut`, `track
// mut`, `changed` and `added` are rejected.

pub struct Pos(pub i32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    #[track_changes]
    pos: Pos,
}

fn main() {
    let removed: Vec<nalfecs::RemovedObject> = Vec::new();
    let _ = nalfecs::removed_iter!(<mut Pos>, &removed);
    let _ = nalfecs::removed_iter!(<?track mut Pos>, &removed);
    let _ = nalfecs::removed_iter!(<changed Pos>, &removed);
    let _ = nalfecs::removed_iter!(<added, Pos>, &removed);
}
