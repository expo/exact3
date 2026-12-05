//! Browser bindings own one device; encoded frames and replies are the only submission boundary.
#![forbid(unsafe_code)]
#[cfg(all(target_arch = "wasm32", feature = "wgpu-oracle"))]
mod browser;
