#![cfg(target_os = "macos")]
#[path = "../../measurements/quad_recording.rs"]
mod recording;
use exact_gpu_device::*;
use exact_gpu_manifest::{MetalMathMode, MetalTarget};
use std::process::Command as Process;

const FORBIDDEN: [&str; 5] = ["naga", "wgpu", "wgpu-core", "wgpu-hal", "wgpu-types"];
fn has_shader_source(bytes: &[u8]) -> bool {
    [
        b"@vertex".as_slice(),
        b"@fragment",
        b"@compute",
        b"@binding",
        b"@group",
    ]
    .iter()
    .any(|s| bytes.windows(s.len()).any(|w| w == *s))
}

#[test]
fn no_translator_shipped() {
    let out = Process::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "tree", "--edges", "normal", "--prefix", "none", "--format", "{p}",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let graph = String::from_utf8(out.stdout).unwrap();
    let names: Vec<_> = graph
        .lines()
        .filter_map(|s| s.split_whitespace().next())
        .collect();
    assert!(names.contains(&"exact-gpu-metal"));
    assert!(!names.iter().any(|n| FORBIDDEN.contains(n)), "{graph}");

    let fixture = recording::quad_frame();
    let wgpu = encode(&fixture);
    assert_eq!(decode(&wgpu).unwrap(), fixture);
    assert!(has_shader_source(&wgpu));
    let recording =
        exact_gpu_bake::rewrite_frames(&[fixture], MetalTarget::MacOs, MetalMathMode::DefaultFast)
            .unwrap();
    assert_eq!(recording.metal_variants.len(), 1);
    let library = &recording.metal_variants[0].metallib;
    assert!(library.starts_with(b"MTLB") && !has_shader_source(library));
    let wire = encode(&recording.frames[0]);
    assert_eq!(decode(&wire).unwrap(), recording.frames[0]);
    assert!(!has_shader_source(&wire));
}
