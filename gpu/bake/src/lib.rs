//! Build-time shader translation and recording rewrite (LLP 1187 D3).
#![forbid(unsafe_code)]
mod reflect;
mod rewrite;
pub use reflect::{reflect_wgsl, shader_key};
pub use rewrite::{RewrittenRecording, rewrite_frames, rewrite_frames_source_only};

mod compiler;
mod metal;
pub use metal::bake_metal;

#[cfg(test)]
mod tests;
