use crate::{
    corpus::{native, replay},
    tests::clear,
    *,
};
#[cfg(debug_assertions)]
use std::time::Instant;

fn frame(commands: Vec<Command>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}

fn assert_refused(device: &mut VulkanDevice, id: u64, frame: &Frame, index: u32, reason: &str) {
    let id = SubmissionId(id);
    device.submit(id, frame);
    let replies = device.poll();
    assert!(
        matches!(&replies[..], [Reply { submission, body: ReplyBody::Refused(r), .. }]
        if *submission == id && r.command_index == index && r.reason.contains(reason)),
        "{replies:?}"
    );
}

fn image(replies: Vec<Reply>) -> Vec<u8> {
    replies
        .into_iter()
        .find_map(|reply| match reply.body {
            ReplyBody::Readback { bytes, .. } => Some(bytes),
            _ => None,
        })
        .unwrap()
}

fn read() -> Frame {
    frame(vec![Command::ReadTexture {
        texture: Handle::new(0, 1),
        into: 1,
    }])
}

#[test]
fn abort_drops_the_recorded_write_and_keeps_handles_available_for_retry() {
    use Command::*;
    let mut d = native(Capabilities::default());
    let mut original = clear([1., 0., 0., 1.]);
    let CreateTexture(_, desc) = &mut original.commands[0] else {
        unreachable!()
    };
    desc.usage = desc.usage | TextureUsage::COPY_DST;
    assert_eq!(
        image(replay(&mut d, SubmissionId(1), &original)),
        [255, 0, 0, 255].repeat(6)
    );
    let blue = [0, 0, 255, 255];
    let mut mixed = Frame {
        commands: vec![
            CreateBuffer(
                Handle::new(2, 1),
                BufferDesc {
                    size: 4,
                    usage: BufferUsage::COPY_DST,
                },
            ),
            WriteTexture(
                Handle::new(0, 1),
                Rect {
                    x: 0,
                    y: 0,
                    width: 3,
                    height: 2,
                },
                ByteRange {
                    offset: 0,
                    length: 24,
                },
                12,
                0,
            ),
            BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view: Handle::new(0, 1),
                    resolve: None,
                    load: ColorLoad::Load,
                    store: Store::Store,
                }],
                depth: None,
                reads: vec![],
                pass: 1,
            }),
            SetScissor(Rect {
                x: 0,
                y: 0,
                width: 4,
                height: 2,
            }),
            EndRenderPass,
        ],
        bytes: blue.repeat(6),
    };
    let serial = d.serial;
    assert_refused(&mut d, 2, &mixed, 3, "scissor exceeds");
    assert_eq!(d.serial, serial);
    assert!(!d.objects.contains_key(&(Kind::Buffer as u32, 2)));
    assert_eq!(
        image(replay(&mut d, SubmissionId(3), &read())),
        [255, 0, 0, 255].repeat(6)
    );
    mixed.commands[3] = SetScissor(Rect {
        x: 0,
        y: 0,
        width: 3,
        height: 2,
    });
    mixed.commands.extend(read().commands);
    assert_eq!(
        image(replay(&mut d, SubmissionId(4), &mixed)),
        blue.repeat(6)
    );
    let diagnostics = d.take_validation_messages();
    assert!(diagnostics.is_empty(), "{}", diagnostics.join("\n"));
}

#[test]
fn rejected_source_and_oversize_creation_keep_the_generation_reusable() {
    use Command::*;
    let mut d = native(Capabilities::default());
    let buffer = CreateBuffer(
        Handle::new(2, 1),
        BufferDesc {
            size: 4,
            usage: BufferUsage::COPY_DST,
        },
    );
    let shader = CreateShaderModule(
        Handle::new(0, 1),
        ByteRange {
            offset: 0,
            length: 0,
        },
        Capabilities::default(),
    );
    assert_refused(
        &mut d,
        1,
        &frame(vec![buffer.clone(), shader]),
        1,
        "run the Vulkan shader bake",
    );
    let CreateTexture(h, mut desc) = clear([0.; 4]).commands.remove(0) else {
        unreachable!()
    };
    desc.size.width = u32::MAX;
    assert_refused(
        &mut d,
        2,
        &frame(vec![buffer.clone(), CreateTexture(h, desc)]),
        1,
        "image limit",
    );
    assert_eq!(d.serial, 0);
    assert!(d.objects.is_empty());
    replay(&mut d, SubmissionId(3), &frame(vec![buffer]));
    assert!(d.objects.contains_key(&(Kind::Buffer as u32, 2)));
}

#[test]
fn fence_path_reads_back_and_recovery_rejects_old_handles() {
    let validation = std::env::var_os("EXACT_VULKAN_VALIDATION").is_some();
    let mut d = VulkanDevice::open(Capabilities::default(), validation, false).unwrap();
    assert_eq!(
        image(replay(&mut d, SubmissionId(1), &clear([1., 0., 0., 1.]))),
        [255, 0, 0, 255].repeat(6)
    );
    assert!(d.recover_device().unwrap_err().contains("device is live"));
    d.cx.trace.borrow_mut().faults = vec![(
        ffi::Point::Completed,
        vk::Result::ERROR_DEVICE_LOST,
        u32::MAX,
    )];
    d.submit(SubmissionId(2), &read());
    let replies: Vec<_> = d
        .poll()
        .into_iter()
        .map(|r| (r.submission, r.body))
        .collect();
    assert!(
        matches!(
            &replies[..],
            [
                (SubmissionId(2), ReplyBody::Committed),
                (SubmissionId(2), ReplyBody::Fault { .. }),
                (SubmissionId(0), ReplyBody::DeviceLost { generation: 1 }),
            ]
        ),
        "{replies:?}"
    );
    assert_refused(&mut d, 3, &read(), 0, "ERROR_DEVICE_LOST");
    let diagnostics = d.take_validation_messages();
    assert!(diagnostics.is_empty(), "{}", diagnostics.join("\n"));
    d.recover_device().unwrap();
    assert_eq!(d.generation(), 2);
    assert_refused(&mut d, 4, &read(), 0, "generation");
    let rebuilt = Frame {
        commands: vec![
            Command::CreateTexture(
                Handle::new(0, 2),
                TextureDesc {
                    size: Size {
                        width: 2,
                        height: 2,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::ReadTexture {
                texture: Handle::new(0, 2),
                into: 0,
            },
        ],
        bytes: vec![],
    };
    assert_eq!(image(replay(&mut d, SubmissionId(5), &rebuilt)), [0; 16]);
    let diagnostics = d.take_validation_messages();
    assert!(diagnostics.is_empty(), "{}", diagnostics.join("\n"));
}

#[cfg(debug_assertions)]
fn upload(bytes: u32) -> Frame {
    Frame {
        commands: vec![Command::WriteBuffer {
            buffer: Handle::new(0, 1),
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: bytes,
            },
        }],
        bytes: vec![7; bytes as usize],
    }
}

#[cfg(debug_assertions)]
fn upload_setup(d: &mut VulkanDevice, retained: u32) {
    let commands = std::iter::once(Command::CreateBuffer(
        Handle::new(0, 1),
        BufferDesc {
            size: 512 << 10,
            usage: BufferUsage::COPY_DST,
        },
    ))
    .chain((1..retained).map(|i| Command::CreateBindGroupLayout(Handle::new(i, 1), vec![])))
    .collect();
    replay(d, SubmissionId(1), &frame(commands));
    settle(d);
}

#[cfg(debug_assertions)]
fn settle(d: &mut VulkanDevice) {
    if !d.flight.is_empty() {
        d.cx.wait(d.serial).unwrap();
    }
    assert!(d.poll().is_empty(), "unexpected reply while settling");
}

#[cfg(debug_assertions)]
fn work_check(extra_submit: bool) {
    for retained in [128, 1024] {
        let mut d = native(Capabilities::default());
        upload_setup(&mut d, retained);
        for bytes in [64 << 10, 512 << 10] {
            let f = upload(bytes);
            d.cx.trace.borrow_mut().hold = true;
            for i in 0..3 {
                replay(&mut d, SubmissionId(i + 2), &f);
            }
            d.cx.trace.borrow_mut().hold = false;
            settle(&mut d);
            d.reset_counters();
            if extra_submit {
                d.cx.trace.borrow_mut().seed = crate::trace::Seed::ExtraSubmit;
            }
            let start = Instant::now();
            for i in 0..100 {
                replay(&mut d, SubmissionId(i + 10), &f);
                replay(&mut d, SubmissionId(i + 110), &frame(vec![]));
            }
            settle(&mut d);
            let c = d.counters();
            eprintln!(
                "retained={retained} changed={bytes} calls={c:?} wall={:?}",
                start.elapsed()
            );
            assert_eq!(
                (c.command_buffers, c.queue_submissions, c.completion_signals),
                (100, 100, 100),
                "one command buffer for work and zero for empty frames"
            );
            assert_eq!(c.upload_bytes, 100 * u64::from(bytes));
            assert_eq!((c.buffer_copies, c.validation_entries), (100, 100));
            assert_eq!(
                (c.staging_allocations, c.resources, c.views, c.pipelines),
                (0, 0, 0, 0)
            );
            assert_eq!(c.buffer_barriers, 200);
            let diagnostics = d.take_validation_messages();
            assert!(diagnostics.is_empty(), "{}", diagnostics.join("\n"));
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn upload_cost_depends_on_changed_bytes_and_empty_frames_do_no_gpu_work() {
    work_check(false);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "one command buffer for work and zero for empty frames")]
fn seeded_extra_native_submit_exceeds_the_frame_bound() {
    work_check(true);
}

#[cfg(debug_assertions)]
fn completion_check(ignore_hold: bool) {
    for timeline in [true, false] {
        let validation = std::env::var_os("EXACT_VULKAN_VALIDATION").is_some();
        let mut d = VulkanDevice::open(Capabilities::default(), validation, timeline).unwrap();
        upload_setup(&mut d, 2);
        d.reset_counters();
        d.cx.trace.borrow_mut().hold = true;
        for i in 0..3 {
            replay(&mut d, SubmissionId(i + 2), &upload(64 << 10));
        }
        replay(
            &mut d,
            SubmissionId(5),
            &frame(vec![Command::Destroy(
                Kind::BindGroupLayout,
                Handle::new(1, 1),
            )]),
        );
        d.cx.wait(d.serial).unwrap();
        if ignore_hold {
            d.cx.trace.borrow_mut().seed = crate::trace::Seed::IgnoreHold;
        }
        d.submit(SubmissionId(6), &upload(64 << 10));
        let replies = d.poll();
        assert!(
            matches!(&replies[..], [Reply { body: ReplyBody::Refused(r), .. }]
            if r.reason.contains("advance or recover completion")),
            "fourth frame crossed held completion"
        );
        assert_eq!(
            (
                d.counters.retired,
                d.counters.staging_allocations,
                d.flight.len()
            ),
            (0, 3, 3)
        );
        d.cx.trace.borrow_mut().hold = false;
        settle(&mut d);
        assert_eq!(d.counters.retired, 1);
        replay(&mut d, SubmissionId(6), &upload(64 << 10));
        settle(&mut d);
        assert_eq!(d.counters.staging_allocations, 3);
        let diagnostics = d.take_validation_messages();
        assert!(diagnostics.is_empty(), "{}", diagnostics.join("\n"));
    }
}

#[cfg(debug_assertions)]
#[test]
fn completion_bounds_submissions_and_defers_retirement() {
    completion_check(false);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "fourth frame crossed held completion")]
fn seeded_early_reuse_crosses_the_completion_bound() {
    completion_check(true);
}

#[test]
fn render_readback_and_shared_presentation_use_one_submission_each() {
    use Command::*;
    let mut d = native(Capabilities::default());
    let mut setup = clear([1., 0., 0., 1.]);
    let CreateTexture(texture, desc) = &mut setup.commands[0] else {
        unreachable!()
    };
    let texture = *texture;
    desc.usage = desc.usage | TextureUsage::TEXTURE_BINDING;
    let render = frame(setup.commands.drain(2..4).collect());
    setup.commands.pop();
    replay(&mut d, SubmissionId(1), &setup);
    let present = frame(vec![Present {
        target: PresentTarget::SharedTexture(texture),
    }]);
    for (i, work) in [(2, render), (3, present), (4, read())] {
        #[cfg(debug_assertions)]
        d.reset_counters();
        let replies = replay(&mut d, SubmissionId(i), &work);
        if i == 4 {
            assert_eq!(image(replies), [255, 0, 0, 255].repeat(6));
        }
        #[cfg(debug_assertions)]
        {
            let c = d.counters();
            assert_eq!(
                (c.command_buffers, c.queue_submissions, c.completion_signals),
                (1, 1, 1)
            );
        }
    }
    let diagnostics = d.take_validation_messages();
    assert!(diagnostics.is_empty(), "{}", diagnostics.join("\n"));
}

/// Native checks run in command order before any Vulkan call: the refusal names the first
/// failing command and nothing is made, recorded or submitted.
#[test]
fn native_refusals_name_the_first_failing_command_and_make_nothing() {
    use Command::*;
    let mut d = native(Capabilities::default());
    let made = |d: &VulkanDevice| d.cx.trace.borrow().created;
    let mut scissor = clear([0.; 4]);
    scissor.commands.insert(
        3,
        SetScissor(Rect {
            x: 0,
            y: 0,
            width: 4,
            height: 2,
        }),
    );
    let before = made(&d);
    assert_refused(&mut d, 1, &scissor, 3, "scissor exceeds");
    let source = CreateShaderModule(
        Handle::new(0, 1),
        ByteRange {
            offset: 0,
            length: 0,
        },
        Capabilities::default(),
    );
    let unknown = ReadTexture {
        texture: Handle::new(7, 1),
        into: 0,
    };
    assert_refused(&mut d, 2, &frame(vec![unknown, source]), 0, "");
    assert_eq!(made(&d), before, "a refused frame makes no Vulkan object");
    assert_eq!((d.serial, d.objects.len()), (0, 0));
    #[cfg(debug_assertions)]
    assert_eq!(d.counters().command_buffers, 0);
}

/// A uniform offset the device's own 16-byte alignment allows but the interface's 256-byte
/// comparison limit does not is refused here as on the reference.
#[test]
fn binding_offsets_are_refused_where_the_reference_refuses_them() {
    use Command::*;
    let bound = |offset| {
        frame(vec![
            CreateBuffer(
                Handle::new(0, 1),
                BufferDesc {
                    size: 512,
                    usage: BufferUsage::UNIFORM,
                },
            ),
            CreateBindGroupLayout(
                Handle::new(0, 1),
                vec![BindingLayout {
                    binding: 0,
                    kind: BindingKind::Uniform,
                    visibility: Stages::Fragment,
                }],
            ),
            CreateBindGroup(
                Handle::new(0, 1),
                Handle::new(0, 1),
                vec![Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(Handle::new(0, 1), offset, 16),
                }],
            ),
        ])
    };
    let mut reference = crate::corpus::oracle(Capabilities::default());
    reference.submit(SubmissionId(1), &bound(16));
    let mut replies = Vec::new();
    while !replies.iter().any(|r: &Reply| {
        matches!(
            r.body,
            ReplyBody::Committed | ReplyBody::Refused(_) | ReplyBody::Fault { .. }
        )
    }) {
        replies.extend(reference.poll());
    }
    assert!(
        !replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
            || replies
                .iter()
                .any(|r| matches!(r.body, ReplyBody::Fault { .. })),
        "the reference accepts offset 16: {replies:?}"
    );
    let mut d = native(Capabilities::default());
    assert!(d.cx.properties.limits.min_uniform_buffer_offset_alignment < 256);
    assert_refused(&mut d, 1, &bound(16), 2, "align the offset to 256");
    replay(&mut d, SubmissionId(2), &bound(256));
}

/// A workload that moves to larger chunks makes a chunk only for a frame that finds every
/// chunk of that size in flight, so at most one per frame in flight (three), whenever
/// completion is observed. The warm-up is three of its frames in flight together; after it,
/// no frame allocates under any completion timing.
#[cfg(debug_assertions)]
fn belt_check(late: Option<crate::trace::Delay>, seed: crate::trace::Seed) {
    let mut d = native(Capabilities::default());
    let mut trace = d.cx.trace.borrow_mut();
    trace.late.delay = late.unwrap_or(trace.late.delay);
    trace.seed = seed;
    drop(trace);
    let buffer = Command::CreateBuffer(
        Handle::new(0, 1),
        BufferDesc {
            size: 4 << 20,
            usage: BufferUsage::COPY_DST,
        },
    );
    replay(&mut d, SubmissionId(1), &frame(vec![buffer]));
    settle(&mut d);
    let in_flight = |d: &mut VulkanDevice, ids: std::ops::Range<u64>, bytes| {
        d.cx.trace.borrow_mut().hold = true;
        for id in ids {
            replay(d, SubmissionId(id), &upload(bytes));
        }
        d.cx.trace.borrow_mut().hold = false;
        settle(d);
    };
    in_flight(&mut d, 2..5, 64 << 10);
    assert_eq!(
        d.counters().staging_allocations,
        3,
        "staging allocation: 1 MiB"
    );
    d.reset_counters();
    for id in 5..37 {
        replay(&mut d, SubmissionId(id), &upload(3 << 19));
    }
    let changed = d.counters().staging_allocations;
    assert!((1..=3).contains(&changed), "staging allocation: {changed}");
    settle(&mut d);
    in_flight(&mut d, 37..40, 3 << 19);
    assert_eq!(
        d.counters().staging_allocations,
        3,
        "staging allocation: three 2 MiB chunks in all"
    );
    d.reset_counters();
    for id in 40..72 {
        replay(&mut d, SubmissionId(id), &upload(3 << 19));
    }
    assert_eq!(
        d.counters().staging_allocations,
        0,
        "staging allocation after the warm-up"
    );
}

#[cfg(debug_assertions)]
#[test]
fn the_belt_keeps_the_chunk_a_changed_workload_needs() {
    use crate::trace::{Delay, Seed};
    for late in [None, Some(Delay::Fixed(0)), Some(Delay::Fixed(3))] {
        belt_check(late, Seed::None);
    }
}

/// One idle chunk per size passes when each frame completes before the next is recorded,
/// and is refused when completion is observed three reads late.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "staging allocation")]
fn seeded_belt_of_one_idle_chunk_is_refused_under_late_completion() {
    use crate::trace::{Delay, Seed};
    belt_check(Some(Delay::Fixed(0)), Seed::OneIdleChunk);
    belt_check(Some(Delay::Fixed(3)), Seed::OneIdleChunk);
}

#[test]
fn legacy_pass_cache_commits_at_acceptance_and_retires_with_its_views() {
    use Command::*;
    let mut d = native(Capabilities::default());
    if d.profile().rendering != Path::Legacy {
        return;
    }
    let red = [255, 0, 0, 255].repeat(6);
    let original = clear([1., 0., 0., 1.]);
    let mut refused = original.clone();
    refused.commands.insert(
        3,
        SetScissor(Rect {
            x: 0,
            y: 0,
            width: 4,
            height: 2,
        }),
    );
    assert_refused(&mut d, 1, &refused, 3, "scissor exceeds");
    assert_eq!(d.passes.counts(), (0, 0));

    d.cx.trace
        .borrow_mut()
        .faults
        .push((ffi::Point::End, vk::Result::ERROR_OUT_OF_HOST_MEMORY, 1));
    assert_refused(&mut d, 2, &original, 0, "ERROR_OUT_OF_HOST_MEMORY");
    assert_eq!(
        d.passes.counts(),
        (0, 0),
        "aborted render objects must not be cached"
    );
    assert_eq!(image(replay(&mut d, SubmissionId(3), &original)), red);
    assert_eq!(d.passes.counts(), (1, 1));

    let mut load = frame(original.commands[2..].to_vec());
    let BeginRenderPass(desc) = &mut load.commands[0] else {
        unreachable!()
    };
    desc.colors[0].load = ColorLoad::Load;
    assert_eq!(image(replay(&mut d, SubmissionId(4), &load)), red);
    assert_eq!(
        d.passes.counts(),
        (2, 1),
        "compatible pass reuses attachment views"
    );

    d.cx.trace.borrow_mut().hold = true;
    d.submit(SubmissionId(5), &load);
    d.submit(
        SubmissionId(6),
        &frame(vec![Destroy(Kind::TextureView, Handle::new(0, 1))]),
    );
    let held = d.poll();
    assert!(
        held.iter()
            .any(|r| r.submission == SubmissionId(6) && r.body == ReplyBody::Committed)
    );
    assert!(
        !held
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Readback { .. }))
    );
    assert_eq!(d.passes.counts(), (2, 1), "view is still in flight");
    d.cx.trace.borrow_mut().hold = false;
    d.cx.wait(d.serial).unwrap();
    assert_eq!(image(d.poll()), red);
    assert_eq!(d.passes.counts(), (2, 0));
    let diagnostics = d.take_validation_messages();
    assert!(diagnostics.is_empty(), "{}", diagnostics.join("\n"));
}
