#[cfg(target_os = "macos")]
#[path = "../../measurements/quads.rs"]
mod quads;

#[cfg(target_os = "macos")]
fn main() {
    use exact_gpu_manifest::decode_metal_manifest;
    let mut device = exact_gpu_metal::MetalDevice::new(Default::default()).unwrap();
    let mut args = std::env::args_os().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("pass the baked fixture directory"));
    assert!(args.next().is_none());
    let manifest = std::fs::read(dir.join("shaders.exm")).unwrap();
    device
        .register_shaders(decode_metal_manifest(&manifest).unwrap())
        .unwrap();
    quads::check(
        &mut device,
        &std::fs::read(dir.join("metal.frame")).unwrap(),
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("requires macOS Metal");
}
