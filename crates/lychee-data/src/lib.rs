//! Read-only World of Warcraft data, relational queries, and asset export.

pub mod asset;
pub mod blte;
pub mod casc;
pub mod cdn;
pub mod db2;
pub mod dbd;
pub mod emulate_proj;
pub mod graph;
pub mod hotfix;
pub mod listfile;
pub mod remote;
pub mod sql;
pub mod tact;
pub mod wago;

mod binary;
mod error;
mod http;

pub use error::{Error, Result};
