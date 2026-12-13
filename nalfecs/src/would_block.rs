/// Returned by [`Container::try_lock_view`](crate::Container::try_lock_view)
/// when a lock it needs is held by someone else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WouldBlock;

impl std::fmt::Display for WouldBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the operation would block")
    }
}

impl std::error::Error for WouldBlock {}
