use std::fmt;

/// A lock could not be taken without waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WouldBlock;

impl fmt::Display for WouldBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a lock could not be taken without waiting")
    }
}

impl std::error::Error for WouldBlock {}
