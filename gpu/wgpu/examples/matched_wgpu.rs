#[path = "../../measurements/quads.rs"]
mod quads;
fn main() {
    let mut device =
        pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Default::default())).unwrap();
    let mut args = std::env::args_os().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("pass the baked fixture directory"));
    assert!(args.next().is_none());
    quads::check(&mut device, &std::fs::read(dir.join("wgpu.frame")).unwrap());
}
