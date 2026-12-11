use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Seed {
    None,
    ExtraBuffer,
    ReuseBeforeCompletion,
    SkipBufferZero,
    KeepStagedBuffer,
    KeepDiscarded,
    NilDepthState,
    /// A present to a layer of another format leaves the drawable unwritten.
    SkipsConversion,
    /// A window's readback reads the drawable before the picture is in it.
    ReadsBeforePicture,
    /// An acquire on `nextDrawable` leaves a stopped link's state unsettled.
    LeavesStopping,
    /// A resize keeps the drawable held before it, and its present takes it.
    PresentsStale,
    /// A snapshot made for one source format serves a source of another.
    SnapshotAnyFormat,
    /// Every submission that leaves work makes the poll deadline, read or not.
    EagerPollDeadline,
    /// Drops resolved per-pass timestamp nanoseconds to `None`.
    DropTimestamps,
}

pub(super) fn extra_buffer(d: &mut MetalDevice) {
    let cmd = d.queue.commandBuffer().unwrap();
    d.count.command_buffers_created(1);
    cmd.commit();
    d.count.command_buffers_committed(1);
    cmd.waitUntilCompleted();
    assert_eq!(cmd.status(), MTLCommandBufferStatus::Completed);
}

pub(super) fn poison_new_buffer(buffer: &ProtocolObject<dyn MTLBuffer>) {
    // Do not depend on the driver handing out dirty memory.
    ffi::write(buffer, 0, &[0xA5; 4][..buffer.length().min(4)]).unwrap();
}

fn frame(commands: Vec<Command>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}

fn create(i: u32) -> Command {
    Command::CreateBuffer(
        Handle::new(i, 1),
        BufferDesc {
            size: 4,
            usage: BufferUsage::COPY_DST,
        },
    )
}

fn upload(i: u32) -> Frame {
    Frame {
        commands: vec![Command::WriteBuffer {
            buffer: Handle::new(i, 1),
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: 4,
            },
        }],
        bytes: vec![42; 4],
    }
}

fn device() -> MetalDevice {
    MetalDevice::new(Capabilities::default()).unwrap()
}

fn submit(d: &mut MetalDevice, number: u64, f: &Frame) -> ReplyBody {
    let id = SubmissionId(number);
    d.submit(id, f);
    let mut replies = d.poll();
    assert_eq!(replies.len(), 1, "{replies:?}");
    let reply = replies.pop().unwrap();
    assert_eq!((reply.submission, reply.generation), (id, 1));
    reply.body
}

fn commit(d: &mut MetalDevice, n: u64, f: &Frame) {
    assert_eq!(submit(d, n, f), ReplyBody::Committed);
}

#[test]
fn empty_frame_commits_nothing() {
    let mut d = device();
    let empty = frame(vec![]);
    for id in 1..=600 {
        commit(&mut d, id, &empty);
    }
    commit(
        &mut d,
        601,
        &frame(vec![Command::CreatePipelineLayout(
            Handle::new(0, 1),
            vec![],
        )]),
    );
    commit(&mut d, 602, &frame(vec![create(0)]));
    commit(
        &mut d,
        603,
        &frame(vec![Command::Destroy(Kind::Buffer, Handle::new(0, 1))]),
    );
    let calls = d.counters();
    assert_eq!(
        (
            calls.command_buffers_created,
            calls.command_buffers_committed,
            calls.events_signaled
        ),
        (0, 0, 0)
    );
}

#[test]
fn anisotropic_sampler_commits_and_refuses_seeded_invalid() {
    let mut d = device();
    let linear = SamplerDesc {
        address: AddressMode::Repeat,
        mag: Filter::Linear,
        min: Filter::Linear,
        mipmap: Filter::Linear,
        compare: None,
    };
    commit(
        &mut d,
        1,
        &frame(vec![
            Command::CreateAnisotropicSampler(Handle::new(0, 1), linear.clone(), 8),
            Command::Destroy(Kind::Sampler, Handle::new(0, 1)),
        ]),
    );
    match submit(
        &mut d,
        2,
        &frame(vec![Command::CreateAnisotropicSampler(
            Handle::new(1, 1),
            SamplerDesc {
                mipmap: Filter::Nearest,
                ..linear
            },
            8,
        )]),
    ) {
        ReplyBody::Refused(r) => assert!(r.reason.contains("anisotropic filter"), "{r:?}"),
        other => panic!("expected refusal, got {other:?}"),
    }
}

fn check_command_buffers(seed: Seed, work: bool) -> Result<(), (u64, u64, u64)> {
    let mut d = device();
    commit(&mut d, 1, &frame(vec![create(0)]));
    d.seed = seed;
    let f = if work { upload(0) } else { frame(vec![]) };
    commit(&mut d, 2, &f);
    let c = d.frame_record().calls;
    let actual = (
        c.command_buffers_created,
        c.command_buffers_committed,
        c.events_signaled,
    );
    let n = u64::from(work);
    (actual == (n, n, n)).then_some(()).ok_or(actual)
}

#[test]
fn seeded_extra_native_command_buffer_is_refused() {
    for work in [false, true] {
        let n = u64::from(work);
        assert_eq!(check_command_buffers(Seed::None, work), Ok(()));
        let actual = check_command_buffers(Seed::ExtraBuffer, work);
        assert_eq!(actual, Err((n + 1, n + 1, n)));
        eprintln!("command-buffer law ({n} expected) refused {actual:?}");
    }
}

fn check_held_completion(seed: Seed) -> Result<(), (u64, u64)> {
    let mut d = device();
    commit(&mut d, 1, &frame(vec![create(0), create(1)]));
    d.hold_completion_at(Some(0));
    commit(&mut d, 2, &upload(0));
    // The test advances the native event but not the value the executor may reap.
    // The seed must not depend on races or recycle memory still in use by the GPU.
    assert!(d.event.waitUntilSignaledValue_timeoutMS(d.serial, 5000));
    d.seed = seed;
    commit(
        &mut d,
        3,
        &frame(vec![Command::Destroy(Kind::Buffer, Handle::new(0, 1))]),
    );
    commit(&mut d, 4, &upload(1));
    let c = d.counters();
    let actual = (c.objects_retired, c.staging_allocations);
    (actual == (0, 2)).then_some(()).ok_or(actual)
}

#[test]
fn seeded_reuse_before_held_completion_is_refused() {
    assert_eq!(check_held_completion(Seed::None), Ok(()));
    let actual = check_held_completion(Seed::ReuseBeforeCompletion);
    assert_eq!(actual, Err((1, 1)));
    eprintln!("held completion refused (retired objects, staging allocations) {actual:?}");
}

#[test]
fn fourth_frame_refuses_without_publishing_until_completion_is_observed() {
    for retained in [1, 8] {
        let mut d = device();
        commit(&mut d, 1, &frame((0..retained).map(create).collect()));
        d.hold_completion_at(Some(0));
        for id in 2..=4 {
            commit(&mut d, id, &upload(0));
        }
        let mut fourth = upload(0);
        fourth.commands.push(create(retained));
        let refused = submit(&mut d, 5, &fourth);
        assert!(matches!(refused, ReplyBody::Refused(r) if r.reason.contains("in-flight limit")));
        assert_eq!(d.serial, 3);
        assert_eq!(d.counters().command_buffers_committed, 3);
        assert!(!d.resources.contains_key(&(Kind::Buffer as u32, retained)));
        d.hold_completion_at(None);
        commit(&mut d, 6, &fourth);
        assert_eq!(d.serial, 4);
    }
}

fn check_zero(seed: Seed) -> Result<(), Vec<u8>> {
    let mut d = device();
    d.seed = seed;
    commit(&mut d, 1, &frame(vec![create(0)]));
    let Object::Buffer(buffer) = &d.resources[&(Kind::Buffer as u32, 0)] else {
        panic!("committed buffer is missing");
    };
    let bytes = ffi::read(buffer, 4, 4, 1).unwrap();
    (bytes == [0; 4]).then_some(()).ok_or(bytes)
}

#[test]
fn seeded_skipped_buffer_zero_is_refused() {
    assert_eq!(check_zero(Seed::None), Ok(()));
    let Err(bytes) = check_zero(Seed::SkipBufferZero) else {
        panic!("uninitialized native buffer passed");
    };
    assert_eq!(bytes, [0xA5; 4]);
    eprintln!("zero initialization refused {bytes:?}");
}

fn check_allocation_refusal(seed: Seed) -> Result<(), &'static str> {
    let mut d = device();
    d.seed = seed;
    d.fail_nth_allocation(2);
    assert!(
        matches!(submit(&mut d, 1, &frame(vec![create(0), create(1)])),
            ReplyBody::Refused(r) if r.command_index == 1 && r.reason == "injected allocation failure")
    );
    assert_eq!(d.frame_record().calls.command_buffers_created, 0);
    assert!(matches!(submit(&mut d, 2, &upload(0)),
        ReplyBody::Refused(r) if r.reason.contains("unknown")));
    if !d.failed_buffer_released() {
        return Err("the aborted frame kept a staged native buffer");
    }
    commit(&mut d, 3, &frame(vec![create(0), create(1)]));
    commit(&mut d, 4, &upload(1));
    Ok(())
}

#[test]
fn seeded_retained_creation_after_abort_is_refused() {
    assert_eq!(check_allocation_refusal(Seed::None), Ok(()));
    let actual = check_allocation_refusal(Seed::KeepStagedBuffer);
    assert_eq!(actual, Err("the aborted frame kept a staged native buffer"));
    eprintln!("creation rollback refused {actual:?}");
}

fn upload_allocations(bytes: u32, discard_idle: bool) -> u64 {
    let mut d = device();
    let mut create = create(0);
    let Command::CreateBuffer(_, desc) = &mut create else {
        unreachable!()
    };
    desc.size = bytes.into();
    commit(&mut d, 1, &frame(vec![create]));
    let finish = |d: &mut MetalDevice| {
        assert!(d.event.waitUntilSignaledValue_timeoutMS(d.serial, 5000));
        assert!(d.poll().is_empty());
    };
    d.hold_completion_at(Some(0));
    for id in 2..=4 {
        commit(&mut d, id, &upload(0));
    }
    d.hold_completion_at(None);
    finish(&mut d);
    assert_eq!(d.counters().staging_allocations, 3);
    let mut large = upload(0);
    large.bytes.resize(bytes as usize, 23);
    let Command::WriteBuffer { bytes: range, .. } = &mut large.commands[0] else {
        unreachable!()
    };
    range.length = bytes;

    for id in 5..=7 {
        commit(&mut d, id, &large);
        finish(&mut d);
    }
    assert_eq!(
        d.belt.largest_request(),
        Some(2 << 20),
        "each staging run fits in 2 MiB"
    );
    d.reset_counters();
    let start = std::time::Instant::now();
    for id in 8..16 {
        if discard_idle {
            d.belt = Default::default();
        }
        commit(&mut d, id, &large);
        finish(&mut d);
    }
    let calls = d.counters();
    assert_eq!(calls.upload_bytes_logical, u64::from(bytes) * 8);
    eprintln!(
        "{bytes} bytes/upload, 8 uploads: {} allocation(s), {:?}",
        calls.staging_allocations,
        start.elapsed()
    );
    calls.staging_allocations
}

#[test]
fn larger_steady_uploads_reuse_completed_chunks() {
    for bytes in [2 << 20, 16 << 20] {
        assert_eq!(upload_allocations(bytes, false), 0, "steady allocations");
    }
}

#[test]
#[should_panic(expected = "steady allocations")]
fn seeded_allocating_each_upload_fails_steady_law() {
    assert_eq!(upload_allocations(2 << 20, true), 0, "steady allocations");
}

#[allow(dead_code)]
#[path = "../../wgpu/tests/fixtures/copy_texture.rs"]
mod copy_fixture;

fn discarded_reads(seed: Seed) -> Vec<Vec<u8>> {
    let mut d = device();
    d.seed = seed;
    d.submit(SubmissionId(1), &copy_fixture::discarded());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut reads = vec![None; 3];
    while reads.iter().any(Option::is_none) {
        for reply in d.poll() {
            match reply.body {
                ReplyBody::Readback { id, bytes, .. } => reads[id as usize] = Some(bytes),
                ReplyBody::Committed | ReplyBody::PassTime { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        assert!(std::time::Instant::now() < deadline);
    }
    reads.into_iter().flatten().collect()
}

/// A texture a pass discarded reads as zero when a copy reads it or writes
/// part of it; the seed that keeps the store's undefined contents is
/// refused by the same bytes.
#[test]
fn seeded_a_discarded_texture_left_undefined_is_refused() {
    let expected = copy_fixture::discarded_expected();
    assert_eq!(discarded_reads(Seed::None), expected);
    let kept = discarded_reads(Seed::KeepDiscarded);
    assert_ne!(kept, expected, "the kept discard read as zero");
    eprintln!("kept discard reads texture 0 as {:?}", &kept[0][..4]);
}

/// The record of discarded textures changes only with a frame that runs: a
/// frame refused between the discarding passes and the copies leaves it, and
/// the copies still read zero.
#[test]
fn a_refused_frame_leaves_the_discarded_record() {
    let mut d = device();
    let whole = copy_fixture::discarded();
    let at = whole
        .commands
        .iter()
        .position(|c| matches!(c, Command::CopyTexture { .. }))
        .unwrap();
    let (passes, copies) = whole.commands.split_at(at);
    let settled = |d: &mut MetalDevice, n: u64, f: &Frame| {
        d.submit(SubmissionId(n), f);
        d.poll()
            .into_iter()
            .map(|r| r.body)
            .find(|b| !matches!(b, ReplyBody::PassTime { .. }))
            .unwrap()
    };
    assert_eq!(
        settled(&mut d, 1, &frame(passes.to_vec())),
        ReplyBody::Committed
    );
    let before = d.discarded.clone();
    assert_eq!(before.len(), 2, "two textures discarded");
    let mut refused = copies.to_vec();
    if let Some(Command::CopyTexture { region, .. }) = refused.first_mut() {
        region.width = 0;
    }
    assert!(matches!(
        settled(&mut d, 2, &frame(refused)),
        ReplyBody::Refused(_)
    ));
    assert_eq!(d.discarded, before);
    d.submit(SubmissionId(3), &frame(copies.to_vec()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut reads = vec![None; 3];
    while reads.iter().any(Option::is_none) {
        for reply in d.poll() {
            if let ReplyBody::Readback { id, bytes, .. } = reply.body {
                reads[id as usize] = Some(bytes);
            }
        }
        assert!(std::time::Instant::now() < deadline);
    }
    let reads: Vec<_> = reads.into_iter().flatten().collect();
    assert_eq!(reads, copy_fixture::discarded_expected());
    assert!(d.discarded.is_empty(), "each read texture is defined");
}

/// Discarded texture entries are keyed by `(texture_handle_index, mip_level)`,
/// pruned on `Command::Destroy`, cleared on `lose_device`, and zeroed when
/// discarded through a `CreateTextureViewMip` view.
#[test]
fn discarded_tracking_prunes_on_destroy_clears_on_loss_and_handles_mip_views() {
    let mut d = device();
    let desc = TextureDesc {
        size: Size {
            width: 8,
            height: 8,
        },
        format: Format::Rgba8Unorm,
        usage: TextureUsage::RENDER_ATTACHMENT
            | TextureUsage::COPY_SRC
            | TextureUsage::COPY_DST
            | TextureUsage::TEXTURE_BINDING,
        samples: SampleCount::One,
        layers: 0,
    };
    // 1. Repeated create -> discard -> destroy must not leak `d.discarded`.
    for i in 1..=8u32 {
        let tex = Handle::new(i, 1);
        let view = Handle::new(i, 1);
        let f = frame(vec![
            Command::CreateTexture(tex, desc.clone()),
            Command::CreateTextureView(view, tex),
            Command::BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view,
                    resolve: None,
                    load: ColorLoad::Clear([Scalar::new(1.0); 4]),
                    store: Store::Discard,
                }],
                depth: None,
                reads: vec![],
                pass: 0,
            }),
            Command::EndRenderPass,
            Command::Destroy(Kind::TextureView, Handle::new(view.index, view.generation)),
            Command::Destroy(Kind::Texture, Handle::new(tex.index, tex.generation)),
        ]);
        d.submit(SubmissionId(u64::from(i)), &f);
        let replies = d.poll();
        assert!(
            replies.iter().any(|r| r.body == ReplyBody::Committed),
            "iteration {i}: {replies:?}"
        );
        assert!(
            d.discarded.is_empty(),
            "Command::Destroy must prune discarded set (iteration {i})"
        );
    }

    // 2. Discarding a `CreateTextureViewMip` view records `(tex.index, base_mip)` and
    //    subsequent ReadTexture on mip 0 zeroes mip 0 when discarded via mip-0 view, while
    //    discarding mip 1 tracks `(tex.index, 1)` and clears on `lose_device`.
    let mip_tex = Handle::new(20, 1);
    let mip0_view = Handle::new(20, 1);
    let mip1_view = Handle::new(21, 1);
    let f = frame(vec![
        Command::CreateMipTexture(mip_tex, desc, 3),
        Command::CreateTextureViewMip {
            handle: mip0_view,
            texture: mip_tex,
            base_mip: 0,
            mip_count: 1,
        },
        Command::CreateTextureViewMip {
            handle: mip1_view,
            texture: mip_tex,
            base_mip: 1,
            mip_count: 1,
        },
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view: mip0_view,
                resolve: None,
                load: ColorLoad::Clear([Scalar::new(1.0); 4]),
                store: Store::Discard,
            }],
            depth: None,
            reads: vec![],
            pass: 0,
        }),
        Command::EndRenderPass,
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view: mip1_view,
                resolve: None,
                load: ColorLoad::Clear([Scalar::new(1.0); 4]),
                store: Store::Discard,
            }],
            depth: None,
            reads: vec![],
            pass: 1,
        }),
        Command::EndRenderPass,
    ]);
    d.submit(SubmissionId(20), &f);
    assert!(d.poll().iter().any(|r| r.body == ReplyBody::Committed));
    assert!(d.discarded.contains(&(20, 0)));
    assert!(d.discarded.contains(&(20, 1)));

    // Reading mip 0 via ReadTexture defines `(20, 0)` (zeroed), leaving `(20, 1)` discarded.
    let read_f = frame(vec![Command::ReadTexture {
        texture: mip_tex,
        into: 9,
    }]);
    d.submit(SubmissionId(21), &read_f);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut got = None;
    while got.is_none() {
        for reply in d.poll() {
            if let ReplyBody::Readback { id: 9, bytes, .. } = reply.body {
                got = Some(bytes);
            }
        }
        assert!(std::time::Instant::now() < deadline);
    }
    assert!(got.unwrap().iter().all(|&b| b == 0));
    assert!(!d.discarded.contains(&(20, 0)));
    assert!(d.discarded.contains(&(20, 1)));

    // 3. `lose_device` clears any remaining discarded entries.
    d.lose_device();
    assert!(d.discarded.is_empty());
}

#[allow(dead_code)]
#[path = "../../wgpu/tests/fixtures/render_modes.rs"]
pub(super) mod modes;

const VALIDATED: &str = "EXACT_METAL_VALIDATED_CHILD";

/// In a child under Metal's API validation, draw with a pipeline without
/// depth; elsewhere, do nothing.
#[test]
fn validated_draw_without_depth() {
    let Some(seed) = std::env::var_os(VALIDATED) else {
        return;
    };
    let rec = exact_gpu_bake::rewrite_frames(
        &[modes::frame(SampleCount::One, false, false)],
        crate::target(),
        exact_gpu_manifest::MetalMathMode::DefaultFast,
    )
    .unwrap();
    let mut d = device();
    if seed == "nil" {
        d.seed = Seed::NilDepthState;
    }
    d.register_shaders(rec.metal_variants).unwrap();
    d.submit(SubmissionId(1), &rec.frames[0]);
    assert!(d.event.waitUntilSignaledValue_timeoutMS(d.serial, 5000));
    let replies = d.poll();
    assert!(
        replies.iter().any(|r| r.body == ReplyBody::Committed),
        "{replies:?}"
    );
}

fn under_validation(seed: &str) -> bool {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::validated_draw_without_depth"])
        .env("MTL_DEBUG_LAYER", "1")
        .env(VALIDATED, seed)
        .output()
        .unwrap()
        .status
        .success()
}

/// A pipeline without depth sets the device's default depth state, which
/// Metal's API validation accepts; the seed sets nil, which it refuses.
#[test]
fn seeded_a_nil_depth_state_is_refused_by_metal_validation() {
    assert!(under_validation("default"));
    assert!(!under_validation("nil"));
}

#[test]
fn supported_capabilities_probe_and_unsupported_request_fails_closed() {
    let supported = MetalDevice::supported_capabilities().expect("probe Metal capabilities");
    let err = MetalDevice::new(Capabilities::MULTI_DRAW_INDIRECT)
        .err()
        .expect("ungranted capability must fail closed before queue creation");
    assert!(err.contains("unavailable Metal capabilities"), "{err}");
    let device = MetalDevice::new(supported).expect("device opens with probed capabilities");
    assert_eq!(device.capabilities(), supported);
}

#[test]
fn timestamp_tick_conversion_rejects_error_value_and_degenerate_calibration() {
    assert_eq!(
        timestamps::convert_ticks(MTLCounterErrorValue, 100, (0, 0), (1000, 1000)),
        None
    );
    assert_eq!(
        timestamps::convert_ticks(10, MTLCounterErrorValue, (0, 0), (1000, 1000)),
        None
    );
    assert_eq!(
        timestamps::convert_ticks(10, 20, (100, 50), (100, 60)),
        None
    );
    assert_eq!(
        timestamps::convert_ticks(10, 20, (100, 50), (200, 50)),
        None
    );
    assert_eq!(
        timestamps::convert_ticks(100, 200, (1000, 500), (2000, 750)),
        Some(400)
    );
    assert_eq!(
        timestamps::convert_ticks(200, 100, (1000, 500), (2000, 750)),
        Some(0)
    );
}

#[test]
fn seeded_metal_timestamp_queries_emit_some_nanos_and_survive_recovery() {
    let supported = MetalDevice::supported_capabilities().expect("probe");
    if !supported.contains(Capabilities::TIMESTAMP_QUERIES) {
        return;
    }
    let rec = exact_gpu_bake::rewrite_frames(
        &[modes::frame(SampleCount::One, false, false)],
        crate::target(),
        exact_gpu_manifest::MetalMathMode::DefaultFast,
    )
    .expect("bake draw frame");
    let run_pass = |seed: Seed, recover: bool| -> Result<Option<u64>, String> {
        let mut d = MetalDevice::new(Capabilities::TIMESTAMP_QUERIES)?;
        d.seed = seed;
        d.register_shaders(rec.metal_variants.clone())?;
        let mut frame = rec.frames[0].clone();
        if recover {
            d.lose_device();
            let _ = d.poll();
            d.recover_device()?;
            assert!(d.capabilities().contains(Capabilities::TIMESTAMP_QUERIES));
            for cmd in &mut frame.commands {
                match cmd {
                    Command::CreateBuffer(h, _) => h.generation = 2,
                    Command::CreateTexture(h, _) | Command::CreateMipTexture(h, _, _) => {
                        h.generation = 2
                    }
                    Command::CreateTextureView(h, t) => {
                        h.generation = 2;
                        t.generation = 2;
                    }
                    Command::CreateBakedShaderModule(h, ..) => h.generation = 2,
                    Command::CreatePipelineLayout(h, gs) => {
                        h.generation = 2;
                        for g in gs {
                            g.generation = 2;
                        }
                    }
                    Command::CreateRenderPipeline(h, desc) => {
                        h.generation = 2;
                        desc.layout.generation = 2;
                        desc.shader.generation = 2;
                    }
                    Command::WriteBuffer { buffer, .. } => buffer.generation = 2,
                    Command::BeginRenderPass(p) => {
                        for c in &mut p.colors {
                            c.view.generation = 2;
                            if let Some(r) = &mut c.resolve {
                                r.generation = 2;
                            }
                        }
                        if let Some(depth) = &mut p.depth {
                            depth.view.generation = 2;
                        }
                        for r in &mut p.reads {
                            r.generation = 2;
                        }
                    }
                    Command::SetPipeline(h) => h.generation = 2,
                    Command::SetVertexBuffer(_, h, ..) => h.generation = 2,
                    Command::SetIndexBuffer(h, ..) => h.generation = 2,
                    Command::ReadTexture { texture, .. } => texture.generation = 2,
                    _ => {}
                }
            }
        }
        d.submit(SubmissionId(1), &frame);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut got = None;
        while got.is_none() {
            for r in d.poll() {
                if let ReplyBody::PassTime { nanos, .. } = r.body {
                    got = Some(nanos);
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for PassTime"
            );
        }
        Ok(got.unwrap())
    };
    assert!(
        run_pass(Seed::None, false).unwrap().is_some(),
        "real Metal draw pass must report Some(ns)"
    );
    assert!(
        run_pass(Seed::DropTimestamps, false).unwrap().is_none(),
        "seeded DropTimestamps must yield None"
    );
    assert!(
        run_pass(Seed::None, true).unwrap().is_some(),
        "recovered Metal device must recreate timestamp buffers and report Some(ns)"
    );
}
