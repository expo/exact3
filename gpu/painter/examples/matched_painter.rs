#[cfg(target_os = "macos")]
#[path = "../../measurements/painter/manifest.rs"]
mod manifest;
#[cfg(target_os = "macos")]
#[path = "../../measurements/readback.rs"]
mod readback;
#[cfg(target_os = "macos")]
#[path = "../tests/support/scenes.rs"]
mod scenes;
#[cfg(target_os = "macos")]
#[path = "../../measurements/canvas.rs"]
mod target;
#[cfg(target_os = "macos")]
fn main() {
    use exact_gpu_device::*;
    let mut device = exact_gpu_metal::MetalDevice::new(Default::default()).unwrap();
    let mut args = std::env::args_os().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("pass the baked fixture directory"));
    assert!(args.next().is_none());
    let shader = manifest::variant(
        std::fs::read(dir.join("painter.metallib")).unwrap(),
        std::fs::read_to_string(dir.join("painter.compiler")).unwrap(),
        std::fs::read(dir.join("painter.manifest-sha256"))
            .expect("load the digest written by the bake")
            .try_into()
            .expect("manifest SHA-256 is 32 bytes"),
    );
    let mut painter = exact_gpu_painter::Painter::new(shader.key, 100, SubmissionId(100));
    device.register_shaders(vec![shader]).unwrap();
    for (i, (_, list)) in scenes::scenes().into_iter().enumerate() {
        let i = i as u32;
        readback::run(&mut device, SubmissionId(1), &target::canvas(i, 64, 64));
        painter
            .replay(
                &mut device,
                Handle::new(i, 1),
                Handle::new(i, 1),
                64,
                64,
                &list,
            )
            .unwrap();
        assert_eq!(
            readback::run(&mut device, SubmissionId(2), &target::read(i)).len(),
            64 * 64 * 4
        );
    }
}
#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("requires macOS Metal");
}
