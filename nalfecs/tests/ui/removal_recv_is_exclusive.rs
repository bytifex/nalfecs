// One task waits on a receiver at a time: `recv` borrows it mutably.

pub struct Pos(pub u32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    pos: Pos,
}

async fn wait_twice(removals: &mut nalfecs::RemovalReceiver) {
    let first = removals.recv();
    let second = removals.recv();
    let _ = (first.await, second.await);
}

fn main() {}
