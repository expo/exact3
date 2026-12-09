use super::*;
use exact_gpu_manifest::vulkan::{ScalarKind, StageInterface, Varying};
use exact_gpu_painter::{DESTINATION_WGSL, PAINTER_WGSL, Painter};
use exact_gpu_wgpu::{WgpuDevice, WgpuShaderSource};
use std::time::{Duration, Instant};
#[path = "../../../measurements/canvas.rs"]
mod canvas;
#[path = "../../../../game/tools/gpu-census/fixtures/drift-vulkan.rs"]
mod drift_vulkan;
#[path = "../../../painter/tests/support/scenes.rs"]
mod scenes;

include!(concat!(env!("OUT_DIR"), "/baked.rs"));

pub(super) fn reseal(mut entries: Vec<BakedVulkanShader>) -> Vec<u8> {
    entries[0].modules[0][2] ^= 1; // SPIR-V generator word, outside the instruction stream.
    entries[0].manifest_sha256 = entries[0].digest();
    exact_gpu_manifest::encode_vulkan_manifest(&entries).unwrap()
}

pub(super) fn installed(device: &VulkanDevice) -> Vec<BakedVulkanShader> {
    device
        .shaders
        .values()
        .map(|shader| shader.artifact.clone())
        .collect()
}

pub(super) fn pinned_fixture() -> Vec<BakedVulkanShader> {
    vec![baked().remove(0).1]
}

#[test]
#[ignore = "requires a Vulkan device"]
fn resealing_a_modified_module_does_not_authorize_its_words() {
    use exact_gpu_manifest::decode_vulkan_manifest;

    let census = drift_vulkan::manifest();
    let register_census = |device: &mut VulkanDevice, bytes: &[u8]| {
        if option_env!("EXACT_VULKAN_MANIFEST_SHA256").is_none() {
            device.register_manifest(bytes)
        } else {
            device.register(crate::host::census_manifest(bytes)?)
        }
    };
    let mut d = native(Capabilities::default());
    let entries = decode_vulkan_manifest(&census).unwrap();
    assert!(!entries.is_empty());
    register_census(&mut d, &census).unwrap();
    let bytes = reseal(entries.clone());
    let error = register_census(&mut d, &bytes).unwrap_err();
    assert!(
        error.contains("outside this build's validated set"),
        "{error}"
    );
    assert_eq!(installed(&d), entries);
}

pub(super) fn oracle(caps: Capabilities) -> WgpuDevice {
    pollster::block_on(WgpuDevice::new_native_comparison(caps)).unwrap()
}

pub(super) fn native(caps: Capabilities) -> VulkanDevice {
    if std::env::var_os("EXACT_VULKAN_VALIDATION").is_some() {
        VulkanDevice::with_validation(caps)
    } else {
        VulkanDevice::new(caps)
    }
    .unwrap()
}

#[test]
#[ignore = "requires a Vulkan device and the validation layer"]
fn seeded_validated_compile_worker_abandonment_refuses_a_clean_log() {
    let open = || VulkanDevice::with_validation(Capabilities::default()).unwrap();
    assert!(open().close_with_validation_messages().unwrap().is_empty());

    let mut device = open();
    let (release, held) = std::sync::mpsc::channel();
    let (entered, working) = std::sync::mpsc::channel();
    let mut task: Option<crate::kept::Task> = Some(Box::new(move || {
        entered.send(()).unwrap();
        held.recv().unwrap();
    }));
    device.launch.kept.grow(1, || task.take(), || Ok(()));
    working.recv_timeout(Duration::from_secs(5)).unwrap();
    let logged = device.close_with_validation_messages();
    release.send(()).unwrap();
    let failure = logged.unwrap_err();
    assert!(
        failure.starts_with("Vulkan teardown abandoned the device"),
        "{failure}"
    );
}

/// Both executors name the same physical device, driver and driver version; the reference
/// does not report its API version, so this executor's is printed beside them.
fn same_adapter(native: &VulkanDevice, reference: &WgpuDevice) {
    let vk = native.adapter_identity();
    let adapter = reference.adapter();
    assert_eq!(format!("{:?}", adapter.backend), "Vulkan");
    assert_eq!((vk.vendor, vk.device), (adapter.vendor, adapter.device));
    let text = |s: Result<&std::ffi::CStr, _>| s.map(|s| s.to_string_lossy().into_owned());
    let properties = native.cx.properties;
    let driver = native.cx.driver;
    let used = (
        text(properties.device_name_as_c_str()).unwrap(),
        text(driver.driver_name_as_c_str()).unwrap(),
        text(driver.driver_info_as_c_str()).unwrap(),
    );
    let api = properties.api_version;
    let version = |v| {
        (
            vk::api_version_major(v),
            vk::api_version_minor(v),
            vk::api_version_patch(v),
        )
    };
    eprintln!(
        "adapter {used:?}, Vulkan {:?}, driver version {:#x}, profile Vulkan {:?} {:?}",
        version(api),
        properties.driver_version,
        version(native.profile().api_version),
        native.profile()
    );
    assert_eq!(used.0, adapter.name);
    if !used.1.is_empty() {
        assert_eq!(
            (used.1, used.2),
            (adapter.driver.clone(), adapter.driver_info.clone())
        );
    }
}

/// The order the interface gives one device's replies: a submission's completion replies
/// (readbacks and its fault) come after its `Committed`, and completion follows the order of
/// the commits; a refused submission has none.
#[derive(Default)]
pub(super) struct Order {
    committed: Vec<u64>,
    completed: usize,
}

impl Order {
    pub fn check(&mut self, id: u64, body: &ReplyBody) {
        match body {
            ReplyBody::Committed => {
                assert!(!self.committed.contains(&id), "{id} committed twice");
                self.committed.push(id);
            }
            ReplyBody::Readback { .. } | ReplyBody::Fault { .. } => {
                let at = self.committed[self.completed..]
                    .iter()
                    .position(|&c| c == id)
                    .unwrap_or_else(|| {
                        panic!("{id} completed before its commit or after a younger one")
                    });
                self.completed += at;
            }
            _ => {}
        }
    }
}

pub(super) fn replay(d: &mut impl Device, id: SubmissionId, frame: &Frame) -> Vec<Reply> {
    let expected = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::ReadTexture { .. }))
        .count();
    d.submit(id, frame);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut out = Vec::new();
    let mut committed = false;
    let mut readbacks = 0;
    while !committed || readbacks < expected {
        let replies = d.poll();
        for reply in &replies {
            assert_eq!((reply.submission, reply.generation), (id, d.generation()));
            match &reply.body {
                ReplyBody::Committed => {
                    assert!(!committed, "duplicate commit");
                    committed = true;
                }
                ReplyBody::Readback { .. } => readbacks += 1,
                ReplyBody::PipelineReady(_) | ReplyBody::PassTime { .. } => {}
                // A frame with a picture is answered once more: nothing here observes a display.
                ReplyBody::Presentation(exact_gpu_device::Presentation::NotReported) => {}
                other => panic!("submission {id:?} failed: {other:?}"),
            }
        }
        out.extend(replies);
        assert!(Instant::now() < deadline, "submission {id:?} timed out");
        if !committed || readbacks < expected {
            std::thread::sleep(Duration::from_micros(100));
        }
    }
    assert_eq!(readbacks, expected);
    out
}

fn pixels(name: &str, actual: &[Reply], expected: &[Reply]) -> usize {
    let compare_meta = |r: &[Reply]| {
        r.iter()
            .filter_map(|reply| match reply.body {
                ReplyBody::Committed => Some((0, 0, reply.submission, reply.generation)),
                ReplyBody::PipelineReady(h) => {
                    Some((1, h.index, reply.submission, reply.generation))
                }
                ReplyBody::PassTime { pass, .. } => {
                    Some((2, pass, reply.submission, reply.generation))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut a = compare_meta(actual);
    let mut e = compare_meta(expected);
    a.sort_by_key(|(kind, slot, sub, generation)| (sub.0, *kind, *slot, *generation));
    e.sort_by_key(|(kind, slot, sub, generation)| (sub.0, *kind, *slot, *generation));
    assert_eq!(a, e, "{name}: reply identities or kinds differ");
    fn reads(replies: &[Reply]) -> impl Iterator<Item = (&Reply, ReadbackId, Size, Format, &[u8])> {
        replies.iter().filter_map(|r| match &r.body {
            ReplyBody::Readback {
                id,
                width,
                height,
                format,
                bytes,
            } => Some((
                r,
                *id,
                Size {
                    width: *width,
                    height: *height,
                },
                *format,
                bytes.as_slice(),
            )),
            _ => None,
        })
    }
    let mut a: Vec<_> = reads(actual).collect();
    let mut e: Vec<_> = reads(expected).collect();
    a.sort_by_key(|(r, id, ..)| (r.submission.0, *id));
    e.sort_by_key(|(r, id, ..)| (r.submission.0, *id));
    assert_eq!(a.len(), e.len(), "{name}: readback count");
    let mut compared = 0;
    for ((ar, aid, asize, afmt, ab), (er, eid, esize, efmt, eb)) in a.into_iter().zip(e) {
        assert_eq!(
            (ar.submission, ar.generation, aid, asize, afmt, ab.len()),
            (er.submission, er.generation, eid, esize, efmt, eb.len()),
            "{name}: readback metadata"
        );
        let different = ab.iter().zip(eb).filter(|(a, b)| a != b).count();
        assert_eq!(
            different,
            0,
            "{name}: differing bytes for readback {aid}; first difference {:?}",
            ab.iter().zip(eb).enumerate().find(|(_, (a, b))| a != b)
        );
        compared += eb.len();
    }
    compared
}

pub(super) fn rewrite(frame: &Frame, shaders: &[(&str, BakedVulkanShader)]) -> Frame {
    let mut out = frame.clone();
    for command in &mut out.commands {
        if let Command::CreateShaderModule(h, source, caps) = command {
            let text = arena(frame, *source).unwrap();
            let key = shaders
                .iter()
                .find(|(wgsl, _)| wgsl.as_bytes() == text)
                .expect("shader baked by the test build")
                .1
                .reflection
                .key;
            *command = Command::CreateBakedShaderModule(*h, key, *caps);
        }
    }
    out
}

fn parity(case: &fixtures::Case, drop_draw: bool, validation: bool) -> usize {
    let open = |caps| VulkanDevice::open(caps, validation, true);
    let mut vk = match open(case.capabilities) {
        Ok(device) => device,
        Err(e)
            if case.direct.is_some()
                && e.contains("ungranted Vulkan capabilities IndirectFirstInstance") =>
        {
            eprintln!("{}: {e}", case.name);
            open(Capabilities::BASE_INSTANCE).unwrap()
        }
        Err(e) => panic!("{}: open the Vulkan executor: {e}", case.name),
    };
    let mut wgpu = match pollster::block_on(WgpuDevice::new_native_comparison(case.capabilities)) {
        Ok(device) => device,
        Err(e)
            if case.direct.is_some()
                && e.contains("unavailable capability IndirectFirstInstance") =>
        {
            assert!(!vk.profile().indirect_first_instance, "{e}");
            eprintln!(
                "{}: reference refused IndirectFirstInstance; comparing both direct draws",
                case.name
            );
            oracle(Capabilities::BASE_INSTANCE)
        }
        Err(e) => panic!("{}: open the reference executor: {e}", case.name),
    };
    same_adapter(&vk, &wgpu);
    let shaders = baked();
    let mut keys = Vec::new();
    let frames: Vec<_> = case
        .frames
        .iter()
        .map(|frame| {
            let frame = rewrite(frame, &shaders);
            keys.extend(frame.commands.iter().filter_map(|c| match c {
                Command::CreateBakedShaderModule(_, key, _) => Some(*key),
                _ => None,
            }));
            frame
        })
        .collect();
    let eligible: Vec<_> = shaders
        .into_iter()
        .filter(|(_, s)| keys.contains(&s.reflection.key))
        .collect();
    wgpu.register_shaders(eligible.iter().map(|(wgsl, s)| source(wgsl, s)).collect())
        .unwrap();
    vk.register(eligible.into_iter().map(|(_, s)| s).collect())
        .unwrap();
    let mut bytes = 0;
    for (i, f) in frames.into_iter().enumerate() {
        if std::env::var_os("EXACT_VULKAN_CASE").is_some() {
            eprintln!(
                "{}: frame {}, {} commands",
                case.name,
                i + 1,
                f.commands.len()
            );
        }
        let id = SubmissionId(i as u64 + 1);
        let mut changed = f.clone();
        if drop_draw {
            let n = changed.commands.len();
            changed.commands.retain(|c| !matches!(c, Command::Draw(..)));
            assert_eq!(n, changed.commands.len() + 1, "quad fixture draw");
        }
        if let Some(direct) = &case.direct {
            let p = vk.profile();
            let reason = if !p.indirect_first_instance {
                Some("ungranted IndirectFirstInstance")
            } else if matches!(direct, Command::DrawIndexed(..))
                && !(p.maintenance5 && p.robustness2)
            {
                Some("requires sized robust index fetch")
            } else {
                None
            };
            if let Some(reason) = reason {
                let index = changed
                    .commands
                    .iter()
                    .position(|c| {
                        matches!(
                            c,
                            Command::DrawIndirect(..) | Command::DrawIndexedIndirect(..)
                        )
                    })
                    .unwrap();
                let made = vk.cx.trace.borrow().created;
                vk.submit(id, &changed);
                let replies = std::mem::take(&mut vk.replies);
                assert!(
                    matches!(&replies[..], [Reply { submission, body: ReplyBody::Refused(r), .. }]
                    if *submission == id && r.command_index as usize == index && r.reason.contains(reason)),
                    "{} expected {reason}: {replies:?}",
                    case.name
                );
                assert_eq!(vk.cx.trace.borrow().created, made);
                eprintln!(
                    "{}: refused command {index} ({reason}); comparing its direct draw",
                    case.name
                );
                changed.commands[index] = direct.clone();
            }
        }
        let expected_frame = if case.direct.is_some()
            && !wgpu
                .capabilities()
                .contains(Capabilities::INDIRECT_FIRST_INSTANCE)
        {
            &changed
        } else {
            &f
        };
        let expected = replay(&mut wgpu, id, expected_frame);
        let actual = replay(&mut vk, id, &changed);
        bytes += pixels(case.name, &actual, &expected);
    }
    assert_eq!(bytes, case.bytes, "{}: compared byte count", case.name);
    assert_clean(vk, case.name);
    bytes
}

/// The completion observations a device withheld; a delayed device that submitted work
/// withheld at least one, so the delay was exercised.
pub(super) fn withheld(device: &VulkanDevice) -> u64 {
    let late = &device.cx.trace.borrow().late;
    assert!(
        late.withheld > 0 || !late.delays() || device.serial == 0,
        "completion delay {:?} never withheld an observation",
        late.delay
    );
    late.withheld
}

fn assert_clean(device: VulkanDevice, fixture: &str) {
    let profile = device.profile();
    let mut messages = validation_messages(device);
    if fixture == "four-sample resolve" {
        messages.retain(|message| !legacy_multisample_advisory(profile, message));
    }
    assert!(messages.is_empty(), "{fixture}: {}", messages.join("\n"));
}

// These fixtures exercise loading or storing a multisampled attachment on the
// first-generation render pass path. The layer advises against that workload.
fn legacy_multisample_advisory(profile: Profile, message: &str) -> bool {
    profile.render_pass2 == Path::Legacy
        && message.starts_with("WARNING: ")
        && message.contains("[ UNASSIGNED-BestPractices-vkCreateRenderPass-image-requires-memory ]")
}

fn validation_messages(device: VulkanDevice) -> Vec<String> {
    withheld(&device);
    device.close_with_validation_messages().unwrap()
}

fn source(wgsl: &str, s: &BakedVulkanShader) -> WgpuShaderSource {
    WgpuShaderSource {
        wgsl: wgsl.into(),
        reflection: s.reflection.clone(),
    }
}

#[test]
fn exact_corpus_on_the_same_adapter() {
    let all = fixtures::cases();
    let mut bytes = 0;
    let mut frames = 0;
    for case in &all {
        if std::env::var("EXACT_VULKAN_CASE").is_ok_and(|name| name != case.name) {
            continue;
        }
        let validation = std::env::var_os("EXACT_VULKAN_VALIDATION").is_some();
        let compared = parity(case, false, validation);
        eprintln!(
            "{}: {} frames, {compared} equal bytes",
            case.name,
            case.frames.len()
        );
        bytes += compared;
        frames += case.frames.len();
    }
    assert!(frames > 0, "no fixture selected");
    eprintln!("{frames} frames, {bytes} equal readback bytes");
}

/// The published parity check: every fixture, with core, synchronization and best-practice
/// validation always on, and each device's diagnostics read after it is destroyed.
#[test]
#[ignore = "needs the Khronos validation layer"]
fn validated_corpus_matches_on_the_same_adapter() {
    let all = fixtures::cases();
    let frames: usize = all.iter().map(|case| case.frames.len()).sum();
    let bytes: usize = all.iter().map(|case| parity(case, false, true)).sum();
    assert_eq!((all.len(), frames), (37, 42), "fixture inventory");
    assert_eq!(bytes, all.iter().map(|case| case.bytes).sum::<usize>());
    eprintln!(
        "{} fixtures, {frames} frames, {bytes} equal readback bytes",
        all.len()
    );
}

/// The blend constant judged against arithmetic as well as against the reference; the
/// seeded frame with every constant zero must differ from it.
#[test]
fn blend_constant_matches_arithmetic() {
    use fixtures::blend_constant::*;
    let read = |frame: &Frame| {
        let frame = rewrite(frame, &baked());
        let mut vk = native(Capabilities::default());
        let keys: Vec<_> = frame
            .commands
            .iter()
            .filter_map(|c| match c {
                Command::CreateBakedShaderModule(_, key, _) => Some(*key),
                _ => None,
            })
            .collect();
        vk.register(
            baked()
                .into_iter()
                .filter(|(_, s)| keys.contains(&s.reflection.key))
                .map(|(_, s)| s)
                .collect(),
        )
        .unwrap();
        let replies = replay(&mut vk, SubmissionId(1), &frame);
        let bytes = replies.into_iter().find_map(|r| match r.body {
            ReplyBody::Readback { bytes, .. } => Some(bytes),
            _ => None,
        });
        bytes.expect("one readback")
    };
    assert_eq!(read(&frame()), expected());
    assert_ne!(read(&ignoring_constants()), expected());
}

/// Texture copies judged against the bytes they must move; the seeded frame that copies
/// each region to its own place must differ.
#[test]
fn texture_copies_match_arithmetic() {
    use fixtures::copy_texture::*;
    let read = |frame: &Frame| {
        let mut vk = native(Capabilities::default());
        let mut reads: Vec<_> = replay(&mut vk, SubmissionId(1), frame)
            .into_iter()
            .filter_map(|r| match r.body {
                ReplyBody::Readback { id, bytes, .. } => Some((id, bytes)),
                _ => None,
            })
            .collect();
        reads.sort();
        reads
            .into_iter()
            .map(|(_, bytes)| bytes)
            .collect::<Vec<_>>()
    };
    assert_eq!(read(&frame()), expected());
    assert_ne!(read(&misplaced()), expected());
    // A discarded texture copies as zero, outside what a copy writes too.
    assert_eq!(read(&discarded()), discarded_expected());
}

#[test]
#[should_panic(expected = "differing bytes for readback")]
fn seeded_omitted_draw_is_refused_by_parity() {
    parity(&fixtures::cases()[0], true, false);
}

struct Record {
    reference: WgpuDevice,
    frames: Vec<(SubmissionId, Frame)>,
}

impl Device for Record {
    fn compiles_source(&self) -> bool {
        self.reference.compiles_source()
    }
    fn generation(&self) -> u32 {
        self.reference.generation()
    }
    fn capabilities(&self) -> Capabilities {
        self.reference.capabilities()
    }
    fn submit(&mut self, id: SubmissionId, frame: &Frame) {
        self.frames.push((id, frame.clone()));
        self.reference.submit(id, frame);
    }
    fn poll(&mut self) -> Vec<Reply> {
        self.reference.poll()
    }
}

#[test]
fn painter_gallery_recordings_match() {
    let mut vk = native(Capabilities::default());
    let mut reference = Record {
        reference: oracle(Capabilities::default()),
        frames: vec![],
    };
    same_adapter(&vk, &reference.reference);
    // The painter's module and the one with the destination-reading entries.
    let modules = || {
        baked()
            .into_iter()
            .filter(|(s, _)| [PAINTER_WGSL, DESTINATION_WGSL].contains(s))
            .collect::<Vec<_>>()
    };
    let key = |wgsl: &str| {
        modules()
            .into_iter()
            .find(|(s, _)| *s == wgsl)
            .unwrap()
            .1
            .reflection
            .key
    };
    let sources = || {
        modules()
            .iter()
            .map(|(wgsl, s)| source(wgsl, s))
            .collect::<Vec<_>>()
    };
    reference.reference.register_shaders(sources()).unwrap();
    vk.register(modules().into_iter().map(|(_, s)| s).collect())
        .unwrap();
    let mut painter = Painter::new(key(PAINTER_WGSL), 100, SubmissionId(100))
        .with_destination(key(DESTINATION_WGSL));
    let mut frames = 0;
    let mut bytes = 0;
    let mut expected_replay = oracle(Capabilities::default());
    expected_replay.register_shaders(sources()).unwrap();
    for (i, (name, list)) in scenes::scenes().into_iter().enumerate() {
        let i = i as u32;
        replay(&mut reference, SubmissionId(1), &canvas::canvas(i, 64, 64));
        painter
            .replay(
                &mut reference,
                Handle::new(i, 1),
                Handle::new(i, 1),
                64,
                64,
                &list,
            )
            .unwrap();
        let expected = replay(&mut reference, SubmissionId(2), &canvas::read(i));
        let mut image = 0;
        for (id, frame) in reference.frames.drain(..) {
            let actual = replay(&mut vk, id, &frame);
            let oracle = replay(&mut expected_replay, id, &frame);
            let compared = pixels(name, &actual, &oracle);
            bytes += compared;
            frames += 1;
            if id == SubmissionId(2) {
                assert_eq!(pixels(name, &oracle, &expected), 64 * 64 * 4);
                image = compared;
            }
        }
        assert_eq!(image, 64 * 64 * 4, "{name}");
    }
    assert_clean(vk, "painter");
    eprintln!("painter: {frames} frames, {bytes} equal readback bytes");
}

#[cfg(debug_assertions)]
#[test]
fn draw_work_counts_spans_and_repeated_state_at_two_sizes() {
    steady_frames(crate::trace::Seed::None);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a steady frame makes no Vulkan object")]
fn seeded_object_per_pass_is_refused_by_the_frame_law() {
    steady_frames(crate::trace::Seed::ObjectPerPass);
}

/// Steady frames: one submission each, a native draw per draw with its spans, repeated state
/// bound once, and no Vulkan object made, counted where every object is made.
#[cfg(debug_assertions)]
fn steady_frames(seed: crate::trace::Seed) {
    use exact_gpu_ring_fixture::case;
    let mut d = native(Capabilities::default());
    let shaders = baked();
    let setup = rewrite(&case(1, 15, 0), &shaders);
    let key = setup
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateBakedShaderModule(_, key, _) => Some(*key),
            _ => None,
        })
        .unwrap();
    d.register(
        shaders
            .into_iter()
            .filter(|(_, s)| s.reflection.key == key)
            .map(|(_, s)| s)
            .collect(),
    )
    .unwrap();
    replay(&mut d, SubmissionId(1), &setup);
    let legacy = d.profile().rendering == Path::Legacy;
    assert_eq!(d.counters().render_passes, u64::from(legacy));
    d.reset_counters();
    replay(&mut d, SubmissionId(2), &case(1, 16, 1));
    let warm = d.counters();
    assert_eq!(warm.framebuffers, u64::from(legacy));
    assert!(warm.render_passes <= u64::from(legacy));
    eprintln!(
        "render warmup: {} new render passes, {} framebuffers",
        warm.render_passes, warm.framebuffers
    );
    d.cx.trace.borrow_mut().seed = seed;
    for draws in [4, 32] {
        let mut frame = case(1, 16, draws);
        let pipeline = frame
            .commands
            .iter()
            .find_map(|c| match c {
                Command::SetPipeline(h) => Some(*h),
                _ => None,
            })
            .unwrap();
        frame.commands = frame
            .commands
            .into_iter()
            .flat_map(|cmd| {
                matches!(cmd, Command::Draw(..))
                    .then_some(Command::SetPipeline(pipeline))
                    .into_iter()
                    .chain([cmd])
            })
            .collect();
        d.reset_counters();
        let made = d.cx.trace.borrow().created;
        let start = Instant::now();
        replay(&mut d, SubmissionId(2 + u64::from(draws)), &frame);
        let c = d.counters();
        // Each frame's one command buffer is the only thing allocated.
        let made = d.cx.trace.borrow().created - made - c.command_buffers;
        assert_eq!(made, 0, "a steady frame makes no Vulkan object");
        assert_eq!((c.render_passes, c.framebuffers), (0, 0));
        eprintln!(
            "{draws} draws: {c:?}, validation entries read={}, wall={:?}",
            c.validation_entries_read(),
            start.elapsed()
        );
        assert_eq!(
            (
                c.command_buffers,
                c.queue_submissions,
                c.completion_signals,
                c.passes
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(
            (
                c.draws,
                c.descriptor_binds,
                c.pipeline_binds,
                c.group_lookups,
                c.vertex_binds
            ),
            (draws as u64, 1, 1, 1, 2)
        );
        assert_eq!(
            (c.staging_allocations, c.resources, c.views, c.pipelines),
            (0, 0, 0, 0)
        );
        assert_eq!(
            (c.draw_vertices, c.draw_instances),
            (u64::from(draws) * 6, u64::from(draws))
        );
    }
    let diagnostics = d.take_validation_messages();
    assert!(diagnostics.is_empty(), "{}", diagnostics.join("\n"));
}

#[path = "device_frames.rs"]
mod device_frames;
#[path = "generated.rs"]
mod generated;
#[path = "generated_frames.rs"]
mod generated_frames;
#[path = "model_tests.rs"]
mod model_tests;
#[path = "probe.rs"]
mod probe;
#[path = "repair_tests.rs"]
mod repair_tests;

#[test]
fn restricted_draws_are_refused_before_recording() {
    let mut d = native(Capabilities::default());
    let p = d.profile();
    if p.vertex_binding != Path::Legacy && p.independent_blend {
        return;
    }
    if p.indirect_first_instance {
        d = native(Capabilities::BASE_INSTANCE | Capabilities::INDIRECT_FIRST_INSTANCE);
    }
    let shaders = baked();
    let mut frame = rewrite(&fixtures::cases()[0].frames[0], &shaders);
    let keys: Vec<_> = frame
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::CreateBakedShaderModule(_, key, _) => Some(*key),
            _ => None,
        })
        .collect();
    d.register(
        shaders
            .into_iter()
            .filter(|(_, shader)| keys.contains(&shader.reflection.key))
            .map(|(_, shader)| shader)
            .collect(),
    )
    .unwrap();
    let assert_refused = |d: &mut VulkanDevice, frame: &Frame, index: usize, name: &str| {
        let made = d.cx.trace.borrow().created;
        d.submit(SubmissionId(1), frame);
        let replies = std::mem::take(&mut d.replies);
        assert!(
            matches!(&replies[..], [Reply { body: ReplyBody::Refused(r), .. }]
            if r.command_index as usize == index && r.reason.contains(name)),
            "{replies:?}"
        );
        assert_eq!(d.cx.trace.borrow().created, made);
        assert_eq!(d.serial, 0);
        eprintln!("command {index}: {name}");
    };
    if !p.independent_blend {
        let index = frame
            .commands
            .iter()
            .position(|c| matches!(c, Command::CreateRenderPipeline(..)))
            .unwrap();
        let mut mixed = frame.clone();
        mixed.commands.truncate(index + 1);
        let Command::CreateRenderPipeline(_, desc) = &mut mixed.commands[index] else {
            unreachable!()
        };
        let mut second = desc.targets[0].clone();
        second.write_mask ^= 1;
        desc.targets.push(second);
        assert_refused(&mut d, &mixed, index, "independent blending unavailable");
    }
    if p.vertex_binding == Path::Legacy && p.indirect_first_instance {
        let case = fixtures::cases()
            .into_iter()
            .find(|c| matches!(c.direct, Some(Command::Draw(..))))
            .unwrap();
        frame = rewrite(&case.frames[0], &baked());
        assert!(d.check(&frame).is_ok());
        let vertex = frame
            .commands
            .iter()
            .find_map(|c| match c {
                Command::SetVertexBuffer(_, h, ..) => Some(*h),
                _ => None,
            })
            .unwrap();
        let desc = frame
            .commands
            .iter_mut()
            .find_map(|c| match c {
                Command::CreateBuffer(h, desc) if *h == vertex => Some(desc),
                _ => None,
            })
            .unwrap();
        desc.size += 4;
        let index = frame
            .commands
            .iter()
            .position(|c| matches!(c, Command::DrawIndirect(..)))
            .unwrap();
        assert_refused(
            &mut d,
            &frame,
            index,
            "GPU-selected vertices need the whole buffer",
        );
        frame.commands[index] = case.direct.unwrap();
        let replies = replay(&mut d, SubmissionId(2), &frame);
        assert!(
            replies
                .iter()
                .any(|r| matches!(r.body, ReplyBody::Readback { .. }))
        );
    }
    assert_clean(d, "restricted draws");
}

#[path = "indirect_readback.rs"]
mod indirect_readback;

#[test]
#[ignore = "requires the qualification Vulkan driver"]
fn both_vulkan_executors_report_the_same_adapter_identity() {
    let vk = native(Capabilities::default());
    let wgpu = oracle(Capabilities::default());
    same_adapter(&vk, &wgpu);
    assert_eq!(vk.adapter_identity(), wgpu.adapter_identity());
}

#[path = "draw_states.rs"]
mod draw_states;
#[path = "launch_tests.rs"]
mod launch_tests;
#[path = "pool_tests.rs"]
mod pool_tests;

fn draw_state_shader() -> (&'static str, BakedVulkanShader) {
    let found = baked()
        .into_iter()
        .find(|(wgsl, _)| *wgsl == draw_states::SHADER);
    found.expect("the build bakes the draw-state shader")
}

/// Registers the draw-state shader and then others of the corpus, one at a time, until the
/// device's shaders hold a run of vertex entries, as a launch manifest's do: such a device
/// expects a run of pipelines (LLP 1187 §9). A shader a restricted device refuses is passed
/// over.
fn register_run(d: &mut VulkanDevice) {
    let first = draw_state_shader().1;
    let others = baked().into_iter().map(|(_, shader)| shader);
    let mut entries = 0;
    for shader in std::iter::once(first.clone()).chain(others.filter(|s| *s != first)) {
        if entries >= crate::resources::RUN {
            break;
        }
        let vertex = shader.reflection.entries.iter();
        let vertex = vertex.filter(|e| e.stage == Stages::Vertex).count();
        if d.register(vec![shader]).is_ok() {
            entries += vertex;
        }
    }
    assert!(
        entries >= crate::resources::RUN,
        "the corpus holds {entries} vertex entries, no run"
    );
}

/// A draw after each change of pipeline, group, vertex slice and index slice paints what the
/// reference paints, each into its own column.
#[test]
fn draws_after_each_change_of_bound_state_match_the_reference() {
    let mut vk = native(Capabilities::default());
    let mut wgpu = oracle(Capabilities::default());
    same_adapter(&vk, &wgpu);
    let (wgsl, shader) = draw_state_shader();
    let frame = draw_states::changes(vk.profile().full_draw_index);
    wgpu.register_shaders(vec![source(wgsl, &shader)]).unwrap();
    let baked = [(wgsl, shader.clone())];
    vk.register(vec![shader]).unwrap();
    let actual = replay(&mut vk, SubmissionId(1), &rewrite(&frame, &baked));
    let expected = replay(&mut wgpu, SubmissionId(1), &frame);
    let width = draw_states::WIDTH as usize;
    assert_eq!(pixels("draw states", &actual, &expected), width * 4 * 4);
    let image = actual
        .iter()
        .find_map(|r| match &r.body {
            ReplyBody::Readback { bytes, .. } => Some(bytes),
            _ => None,
        })
        .unwrap();
    let draws = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::Draw(..) | Command::DrawIndexed(..)))
        .count();
    // Each change shows: a column differs from the one before it, except that the 32-bit
    // indices select the vertices the 16-bit ones did, and the last differs from the clear.
    let column = |x: usize| &image[x * 4..x * 4 + 4];
    for x in 1..draws.min(7) {
        assert_ne!(column(x), column(x - 1), "columns {} and {x}", x - 1);
    }
    if draws == 8 {
        assert_eq!(column(7), column(6));
    }
    assert_ne!(column(draws - 1), [0, 0, 0, 255]);
    assert_clean(vk, "draw states");
}

/// Each invalid pass's last command, and what the preflight answers to its frame.
fn draw_state_answers(
    seed: crate::trace::Seed,
) -> Vec<(draw_states::Invalid, u32, Result<(), Refusal>)> {
    let p = native(Capabilities::default()).profile();
    let caps = if p.indirect_first_instance {
        Capabilities::INDIRECT_FIRST_INSTANCE
    } else {
        Capabilities::default()
    };
    let mut d = native(caps);
    let (wgsl, shader) = draw_state_shader();
    let baked = [(wgsl, shader.clone())];
    d.register(vec![shader]).unwrap();
    d.cx.trace.borrow_mut().seed = seed;
    let strict = p.vertex_binding != Path::Legacy && p.robustness2;
    let cases = draw_states::invalid(strict, p.full_draw_index, p.indirect_first_instance);
    let answer = |case: draw_states::Invalid| {
        let frame = rewrite(&draw_states::frame(case.pass.clone()), &baked);
        let end = frame
            .commands
            .iter()
            .position(|c| matches!(c, Command::EndRenderPass));
        let answer = d.check(&frame).map(|_| ());
        (case, end.unwrap() as u32 - 1, answer)
    };
    cases.into_iter().map(answer).collect()
}

#[test]
fn a_draw_made_invalid_after_a_valid_one_is_refused_at_its_command() {
    for (case, index, answer) in draw_state_answers(crate::trace::Seed::None) {
        assert!(
            matches!(&answer, Err(r) if r.command_index == index && r.reason.contains(case.refusal)),
            "{}: {answer:?}, not command {index}: {}",
            case.name,
            case.refusal
        );
        eprintln!("{}: command {index}: {}", case.name, case.refusal);
    }
}

/// A check kept across a pipeline, group or vertex slice bound anew accepts the invalid draw
/// that follows it, and every other invalid draw is still refused.
#[test]
fn seeded_stale_draw_checks_are_refused() {
    use crate::trace::Seed;
    use draw_states::Change;
    for (seed, kept) in [
        (Seed::StalePipeline, Change::Pipeline),
        (Seed::StaleGroup, Change::Group),
        (Seed::StaleVertices, Change::Vertices),
    ] {
        let answers = draw_state_answers(seed);
        assert!(answers.iter().any(|(case, ..)| case.change == kept));
        for (case, index, answer) in answers {
            if case.change == kept {
                assert!(answer.is_ok(), "{seed:?} {}: {answer:?}", case.name);
            } else {
                assert!(
                    matches!(&answer, Err(r) if r.command_index == index && r.reason.contains(case.refusal)),
                    "{seed:?} {}: {answer:?}",
                    case.name
                );
            }
        }
    }
}
