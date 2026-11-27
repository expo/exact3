use exact_gpu_device::*;
#[path = "readback.rs"]
mod readback;
pub fn check(device: &mut impl Device, wire: &[u8]) {
    let pixels = readback::run(device, SubmissionId(1), &decode(wire).unwrap());
    assert_eq!(pixels.len(), 256 * 256 * 4);
    for (color, count) in [
        ([0, 0, 0, 255], 52736),
        ([255, 0, 0, 255], 9600),
        ([0, 255, 0, 255], 3200),
    ] {
        assert_eq!(
            pixels.chunks_exact(4).filter(|p| *p == color).count(),
            count
        );
    }
}
