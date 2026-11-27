//! Generate the inputs passed to the measured executables. They do not link the bake.
#[path = "../../measurements/painter/manifest.rs"]
mod painter;
#[path = "../../measurements/quads/manifest.rs"]
mod quads;
#[path = "../../measurements/quad_recording.rs"]
mod recording;

use exact_gpu_bake::{bake_metal, rewrite_frames};
use exact_gpu_device::encode;
use exact_gpu_manifest::{BakedMetalVariant, MetalMathMode, MetalTarget};
use std::{fs, path::Path};

fn write_variant(dir: &Path, name: &str, shader: BakedMetalVariant) {
    fs::write(dir.join(format!("{name}.metallib")), shader.metallib).unwrap();
    fs::write(
        dir.join(format!("{name}.manifest-sha256")),
        shader.manifest_sha256,
    )
    .unwrap();
    fs::write(
        dir.join(format!("{name}.compiler")),
        shader.abi.compiler_version,
    )
    .unwrap();
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("pass the output directory"));
    assert!(args.next().is_none());
    let frame = recording::quad_frame();
    fs::write(dir.join("wgpu.frame"), encode(&frame)).unwrap();
    let baked = rewrite_frames(&[frame], MetalTarget::MacOs, MetalMathMode::DefaultFast).unwrap();
    let [shader] = baked.metal_variants.try_into().unwrap();
    assert_eq!(
        quads::variant(
            shader.metallib.clone(),
            shader.abi.compiler_version.clone(),
            shader.manifest_sha256
        ),
        shader,
        "quad fixture registration must match the bake"
    );
    fs::write(dir.join("metal.frame"), encode(&baked.frames[0])).unwrap();
    write_variant(&dir, "quads", shader);
    let shader = bake_metal(
        exact_gpu_painter::PAINTER_WGSL,
        &[exact_gpu_painter::vertex_layout()],
        MetalTarget::MacOs,
        MetalMathMode::Safe,
    )
    .unwrap();
    assert_eq!(
        painter::variant(
            shader.metallib.clone(),
            shader.abi.compiler_version.clone(),
            shader.manifest_sha256
        ),
        shader,
        "painter fixture registration must match the bake"
    );
    write_variant(&dir, "painter", shader);
}
