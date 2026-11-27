use exact_gpu_bake::rewrite_frames;
use exact_gpu_device::*;
use exact_gpu_manifest::{MetalMathMode, MetalTarget};
use exact_gpu_metal::MetalDevice;
use exact_gpu_wgpu::{WgpuDevice, WgpuShaderSource};
use std::time::{Duration, Instant};

pub fn bake(frames: &[Frame]) -> exact_gpu_bake::RewrittenRecording {
    rewrite_frames(frames, MetalTarget::MacOs, MetalMathMode::DefaultFast).unwrap()
}
pub fn replay(device: &mut impl Device, frames: &[Frame]) -> Vec<Reply> {
    let mut out = vec![];
    for (i, frame) in frames.iter().enumerate() {
        let id = SubmissionId(i as u64 + 1);
        let start = out.len();
        let reads = frame
            .commands
            .iter()
            .filter(|c| matches!(c, Command::ReadTexture { .. }))
            .count();
        device.submit(id, frame);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            for reply in device.poll() {
                assert_eq!(
                    (reply.submission, reply.generation),
                    (id, device.generation())
                );
                assert!(
                    !matches!(
                        reply.body,
                        ReplyBody::Refused(_)
                            | ReplyBody::Fault { .. }
                            | ReplyBody::DeviceLost { .. }
                    ),
                    "{reply:?}"
                );
                out.push(reply);
            }
            let replies = &out[start..];
            if replies
                .iter()
                .any(|r| matches!(r.body, ReplyBody::Committed))
                && replies
                    .iter()
                    .filter(|r| matches!(r.body, ReplyBody::Readback { .. }))
                    .count()
                    == reads
            {
                break;
            }
            assert!(Instant::now() < deadline, "submission {id:?} timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    out
}
pub fn assert_byte_equal_with_wgpu(frames: &[Frame]) -> Vec<Vec<u8>> {
    parity_with_caps(frames, Capabilities::default())
}
pub fn parity_with_caps(frames: &[Frame], caps: Capabilities) -> Vec<Vec<u8>> {
    parity_with_native_change(frames, caps, |_| {})
}
pub fn parity_with_native_change(
    frames: &[Frame],
    caps: Capabilities,
    change: impl FnOnce(&mut [Frame]),
) -> Vec<Vec<u8>> {
    let mut recording = bake(frames);
    let mut native = MetalDevice::new(caps).unwrap();
    native.attach_surface(SurfaceId(0));
    native.register_shaders(recording.metal_variants).unwrap();
    let mut oracle = pollster::block_on(WgpuDevice::new_native_comparison(caps)).unwrap();
    oracle
        .attach(
            SurfaceId(0),
            Handle::new(0, 1),
            Size {
                width: 256,
                height: 256,
            },
        )
        .unwrap();
    oracle
        .register_shaders(
            recording
                .sources
                .into_iter()
                .map(|s| WgpuShaderSource {
                    wgsl: s.wgsl,
                    reflection: s.reflection,
                })
                .collect(),
        )
        .unwrap();
    let expected = replay(&mut oracle, &recording.frames);
    change(&mut recording.frames);
    let actual = replay(&mut native, &recording.frames);
    // Completion order between different readback IDs is independent of CPU acknowledgements.
    fn split(replies: Vec<Reply>) -> (Vec<Reply>, Vec<Reply>) {
        let (mut reads, sync): (Vec<_>, Vec<_>) = replies
            .into_iter()
            .partition(|r| matches!(r.body, ReplyBody::Readback { .. }));
        reads.sort_by_key(|r| match r.body {
            ReplyBody::Readback { id, .. } => (r.submission.0, id),
            _ => unreachable!(),
        });
        (sync, reads)
    }
    let (a, actual) = split(actual);
    let (b, expected) = split(expected);
    assert_eq!(a, b);
    assert_eq!(actual.len(), expected.len());
    actual
        .into_iter()
        .zip(expected)
        .map(|(a, b)| {
            let unpack = |r: Reply| match r.body {
                ReplyBody::Readback {
                    id,
                    width,
                    height,
                    format,
                    bytes,
                } => (
                    (r.submission, r.generation, id, width, height, format),
                    bytes,
                ),
                _ => unreachable!(),
            };
            let (key, bytes) = unpack(a);
            let (expected_key, expected) = unpack(b);
            assert_eq!(key, expected_key);
            assert_eq!(bytes.len(), expected.len());
            assert_eq!(
                bytes
                    .iter()
                    .zip(expected)
                    .filter(|(a, b)| **a != *b)
                    .count(),
                0,
                "differing bytes for {key:?}"
            );
            bytes
        })
        .collect()
}
