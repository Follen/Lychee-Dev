//! Native Windows UI emulator host.
#![cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]

pub mod adapter;
pub mod intl;
pub mod ipc;
pub mod render;
pub mod scene;
pub mod text;
pub mod visual_diff;
pub mod workbench;
