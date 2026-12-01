//! Immutable snapshots and agent-facing queries for pinned WoW UI source.
pub mod git_store;
pub mod index;
pub mod ops;

use std::io;

/// I/O result for source loading and index verification.
pub type Result<T> = io::Result<T>;

pub(crate) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
