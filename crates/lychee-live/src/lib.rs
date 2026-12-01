//! Live v2 workbench transactions and read-only diagnostics.

pub mod channel;
pub mod delivery;
pub mod desktop;
pub mod doctor;
pub mod journal;
pub mod memory;
pub mod protocol;

use std::io;

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn pending(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, reason)
}
