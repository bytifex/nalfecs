//! A view from `lock_view_async` holds locks of this thread: a future that
//! can move between threads (like a `tokio::spawn` task) cannot hold it
//! across an `.await`.

pub struct Pos(pub f32);

#[nalfecs::object]
pub struct Ball {
    pos: Pos,
}

fn spawn<F: std::future::Future + Send>(_task: F) {}

fn main() {
    let container = nalfecs::Container::builder().with::<Ball>().build();
    let desc = container.view_descriptor(nalfecs::type_descriptors!(<Pos>));
    spawn(async {
        let view = container.lock_view_async(&desc).await;
        std::future::ready(()).await;
        drop(view);
    });
}
