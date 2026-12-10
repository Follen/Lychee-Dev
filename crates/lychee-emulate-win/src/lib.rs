//! Native Windows UI emulator host.
#![cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]

pub mod adapter;
pub mod audio;
pub mod intl;
mod intl_adapter;
pub use intl_adapter::WinIcuIntlProvider;
pub use text::DirectWriteTextMeasurer;
pub mod ipc;
pub mod render;
pub mod scene;
pub mod text;
pub mod visual_diff;
pub mod workbench;
