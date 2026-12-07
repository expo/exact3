//! A second frame on one device: a frame is submitted and read back, its resources are
//! destroyed, and the same frame with fresh handles is submitted again. The fence path
//! must stay clean under validation; the timeline path's diagnostics are the pinned
//! layer's (awaited.toml, `timeline_host_waits`) and are printed, not asserted.
use crate::{corpus::replay, profile::Path, trace::Seed, *};

const UPLOAD: u64 = 3 << 20;

/// The fixture's scene at handle slot `slot`, every object it creates destroyed at its end,
/// and with `upload`, a buffer written with three mebibytes first, past one staging chunk.
fn frame(slot: u32, upload: bool) -> Frame {
    let size = Size {
        width: 256,
        height: 256,
    };
    let mut scene = exact_gpu_web_fixture::scene_at(1, SurfaceId(0), size, slot);
    assert!(matches!(
        scene.commands.pop(),
        Some(Command::Present { .. })
    ));
    let mut frame = crate::corpus::rewrite(&scene, &crate::corpus::baked());
    if upload {
        let buffer = Handle::new(slot * 100 + 50, 1);
        let offset = frame.bytes.len() as u32;
        frame.bytes.extend((0..UPLOAD).map(|i| i as u8));
        let written = [
            Command::CreateBuffer(
                buffer,
                BufferDesc {
                    size: UPLOAD,
                    usage: BufferUsage::COPY_DST | BufferUsage::VERTEX,
                },
            ),
            Command::WriteBuffer {
                buffer,
                offset: 0,
                bytes: ByteRange {
                    offset,
                    length: UPLOAD as u32,
                },
            },
        ];
        frame.commands.splice(0..0, written);
    }
    fn erase<T>(h: &Handle<T>) -> Handle<()> {
        Handle::new(h.index, h.generation)
    }
    let destroyed: Vec<_> = frame
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::CreateBuffer(h, _) => Some((Kind::Buffer, erase(h))),
            Command::CreateTexture(h, _) => Some((Kind::Texture, erase(h))),
            Command::CreateTextureView(h, _) => Some((Kind::TextureView, erase(h))),
            Command::CreateSampler(h, _) | Command::CreateAnisotropicSampler(h, _, _) => {
                Some((Kind::Sampler, erase(h)))
            }
            Command::CreateBindGroupLayout(h, _) => Some((Kind::BindGroupLayout, erase(h))),
            Command::CreateBindGroup(h, _, _) => Some((Kind::BindGroup, erase(h))),
            Command::CreatePipelineLayout(h, _) => Some((Kind::PipelineLayout, erase(h))),
            Command::CreateBakedShaderModule(h, _, _) => Some((Kind::ShaderModule, erase(h))),
            Command::CreateRenderPipeline(h, _) => Some((Kind::RenderPipeline, erase(h))),
            _ => None,
        })
        .collect();
    let views = destroyed.iter().filter(|(k, _)| *k == Kind::TextureView);
    let rest = destroyed.iter().filter(|(k, _)| *k != Kind::TextureView);
    let ordered: Vec<_> = views.chain(rest).copied().collect();
    let destroys = ordered
        .into_iter()
        .rev()
        .map(|(k, h)| Command::Destroy(k, h));
    frame.commands.extend(destroys);
    frame
}

/// The diagnostics after the first frame and after the second, and the completion path.
fn twice(timeline: bool, upload: bool, seed: Seed) -> (Vec<String>, Vec<String>, Path) {
    let mut d = VulkanDevice::open(Capabilities::default(), true, timeline).unwrap();
    d.cx.trace.borrow_mut().seed = seed;
    let shaders = crate::corpus::baked();
    d.register(shaders.into_iter().map(|(_, s)| s).collect())
        .unwrap();
    let path = d.profile().completion;
    let first = replay(&mut d, SubmissionId(1), &frame(0, upload));
    let after_first = d.cx.take_diagnostics();
    #[cfg(debug_assertions)]
    let staged = d.counters().staging_allocations;
    let second = replay(&mut d, SubmissionId(2), &frame(1, upload));
    // The second frame's uploads reuse the first frame's retired staging chunks.
    #[cfg(debug_assertions)]
    assert_eq!(
        d.counters().staging_allocations,
        staged,
        "no staging chunk was recycled"
    );
    let readback = |replies: &[Reply]| {
        replies.iter().find_map(|r| match &r.body {
            ReplyBody::Readback { bytes, .. } => Some(bytes.clone()),
            _ => None,
        })
    };
    assert_eq!(
        readback(&first),
        readback(&second),
        "the second frame drew another picture"
    );
    assert!(readback(&first).is_some());
    let log = d.cx.diagnostic_log();
    drop(d);
    let after_second = std::mem::take(&mut *log.lock().unwrap());
    (after_first, after_second, path)
}

fn errors(messages: &[String]) -> Vec<&String> {
    messages.iter().filter(|m| m.contains("ERROR")).collect()
}

#[test]
#[ignore = "needs the Khronos validation layer"]
fn validated_second_frame_on_one_device() {
    let mut hazards = Vec::new();
    for timeline in [true, false] {
        for upload in [false, true] {
            let (first, second, path) = twice(timeline, upload, Seed::None);
            let name = format!("completion {path:?}, upload {upload}");
            eprintln!(
                "{name}: first frame {} messages ({} errors), second frame {} ({} errors)",
                first.len(),
                errors(&first).len(),
                second.len(),
                errors(&second).len()
            );
            for m in first.iter().chain(&second).take(3) {
                eprintln!("  {}", m.chars().take(400).collect::<String>());
            }
            if path == Path::Legacy && (!first.is_empty() || !second.is_empty()) {
                hazards.push(format!("{name}: {:?}", [first, second].concat()));
            }
        }
    }
    assert!(hazards.is_empty(), "the fence path reported: {hazards:?}");
}

/// The fence path's errors over both frames of each case, with `seed`.
fn fence_errors(seed: Seed) -> Vec<String> {
    let mut found = Vec::new();
    for upload in [false, true] {
        let (first, second, path) = twice(false, upload, seed);
        assert_eq!(path, Path::Legacy);
        found.extend(errors(&first).into_iter().chain(errors(&second)).cloned());
    }
    found
}

/// The check refuses a missing barrier the executor owns. A recycled staging chunk is
/// reached only after the host's wait for its last use, and the submission makes the
/// host's writes visible, so without the barrier it records there is still no hazard.
#[test]
#[ignore = "needs the Khronos validation layer"]
fn validated_second_frame_seeds() {
    let missing = fence_errors(Seed::BufferVisibility);
    assert!(
        missing
            .iter()
            .any(|m| m.contains("SYNC-HAZARD-READ-AFTER-WRITE")),
        "a dropped shader-read barrier passed: {missing:?}"
    );
    eprintln!("dropped shader-read barrier: {} errors", missing.len());
    let unprepared = fence_errors(Seed::ChunkUnprepared);
    eprintln!(
        "dropped recycled-chunk barrier: {} errors",
        unprepared.len()
    );
    assert!(unprepared.is_empty(), "{unprepared:?}");
}
