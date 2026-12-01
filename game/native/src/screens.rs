//! The screen a host's types default to: wgpu's where the binary has it, else
//! the platform executor's. A binary built without the `wgpu` feature links no wgpu.

/// What became of the last present to a window, or of a wait for its texture.
#[cfg(feature = "wgpu")]
pub use exact_gpu_wgpu::Presented;

/// What became of the last present to a window, or of a wait for its texture.
#[cfg(not(feature = "wgpu"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// The frame reached the window (a texture is held for it).
    Shown,
    /// Nothing was shown (the window is covered, outdated or slow); draw again.
    Again,
    /// The surface is lost: make a new one from the window and renew it.
    Lost,
    /// The device is lost: recover it, and draw again on the one made.
    Device,
}

#[cfg(feature = "wgpu")]
pub type DefaultScreen = exact_gpu_wgpu::WgpuDevice;
#[cfg(feature = "wgpu")]
pub type DefaultSurface = exact_gpu_wgpu::WindowSurface;

#[cfg(all(not(feature = "wgpu"), target_os = "macos"))]
pub type DefaultScreen = crate::metal::MetalScreen;
#[cfg(all(not(feature = "wgpu"), target_os = "macos"))]
pub type DefaultSurface = crate::metal::WindowLayer;

#[cfg(all(not(feature = "wgpu"), target_os = "linux"))]
pub type DefaultScreen = crate::vulkan::VulkanScreen;
#[cfg(all(not(feature = "wgpu"), target_os = "linux"))]
pub type DefaultSurface = std::sync::Arc<winit::window::Window>;
