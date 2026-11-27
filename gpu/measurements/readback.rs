use exact_gpu_device::*;
use std::time::{Duration, Instant};
pub fn run(d: &mut impl Device, id: SubmissionId, f: &Frame) -> Vec<u8> {
    let reads = f
        .commands
        .iter()
        .filter(|c| matches!(c, Command::ReadTexture { .. }))
        .count();
    let mut left = reads;
    let mut committed = false;
    let mut pixels = vec![];
    d.submit(id, f);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !committed || left > 0 {
        for reply in d.poll() {
            assert_eq!(reply.submission, id);
            match reply.body {
                ReplyBody::Readback { bytes, .. } => {
                    left -= 1;
                    pixels = bytes
                }
                ReplyBody::Committed => committed = true,
                ReplyBody::PassTime { .. } | ReplyBody::PipelineReady(_) => {}
                error => panic!("{error:?}"),
            }
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now()
    }
    pixels
}
