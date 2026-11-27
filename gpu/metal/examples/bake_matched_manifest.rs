//! Produce the matching 100-quad frame and native manifest outside the loader.
#[cfg(target_os = "macos")]
#[path = "../../measurements/quad_recording.rs"]
mod recording;

#[cfg(target_os = "macos")]
fn main() {
    use exact_gpu_manifest::{MetalMathMode, MetalTarget};
    let mut args = std::env::args_os().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("pass the fixture output directory"));
    assert!(args.next().is_none());
    let baked = exact_gpu_bake::rewrite_frames(
        &[recording::quad_frame()],
        MetalTarget::MacOs,
        MetalMathMode::DefaultFast,
    )
    .unwrap();
    std::fs::write(
        dir.join("metal.frame"),
        exact_gpu_device::encode(&baked.frames[0]),
    )
    .unwrap();
    baked
        .write_metal_manifest(&dir.join("shaders.exm"))
        .unwrap();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("requires the macOS Metal toolchain");
}
