#[cfg(target_os = "macos")]
#[path = "../../measurements/quads/manifest.rs"]
mod manifest;
#[cfg(target_os = "macos")]
#[path = "../../measurements/quads.rs"]
mod quads;
#[cfg(target_os = "macos")]
fn main() {
    let mut device = exact_gpu_metal::MetalDevice::new(Default::default()).unwrap();
    let mut args = std::env::args_os().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("pass the baked fixture directory"));
    assert!(args.next().is_none());
    let shader = manifest::variant(
        std::fs::read(dir.join("quads.metallib")).unwrap(),
        std::fs::read_to_string(dir.join("quads.compiler")).unwrap(),
        std::fs::read(dir.join("quads.manifest-sha256"))
            .expect("load the digest written by the bake")
            .try_into()
            .expect("manifest SHA-256 is 32 bytes"),
    );
    device.register_shaders(vec![shader]).unwrap();
    quads::check(
        &mut device,
        &std::fs::read(dir.join("metal.frame")).unwrap(),
    );
}
#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("requires macOS Metal");
}
