#![cfg(not(target_arch = "wasm32"))]

use exact_gpu_device::*;
use exact_gpu_wgpu::WgpuDevice;
use std::time::{Duration, Instant};

const COMPUTE_WGSL: &str = r#"
@group(0) @binding(0) var<storage, read_write> out_buf: array<u32>;
@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    var acc: u32 = gid.x + 1u;
    for (var i: u32 = 0u; i < 64u; i = i + 1u) {
        acc = (acc * 1664525u + 1013904223u) ^ i;
    }
    out_buf[gid.x] = acc;
}
"#;

fn adapter_supports_timestamps() -> bool {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .expect("host GPU adapter");
    adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY)
}

fn build_timed_frame(render_pass_id: u32, compute_pass_id: u32, split_with_write: bool) -> Frame {
    let mut bytes = Vec::new();
    let push = |buf: &mut Vec<u8>, data: &[u8]| {
        let offset = buf.len() as u32;
        buf.extend_from_slice(data);
        ByteRange {
            offset,
            length: data.len() as u32,
        }
    };
    let shader = push(&mut bytes, COMPUTE_WGSL.as_bytes());
    let entry = push(&mut bytes, b"main");
    let zero_word = push(&mut bytes, &0u32.to_le_bytes());

    let tex = Handle::new(1, 1);
    let view = Handle::new(1, 1);
    let buf = Handle::new(1, 1);
    let sm = Handle::new(1, 1);
    let bgl = Handle::new(1, 1);
    let bg = Handle::new(1, 1);
    let pl = Handle::new(1, 1);
    let cp = Handle::new(1, 1);

    let mut commands = vec![
        Command::CreateTexture(
            tex,
            TextureDesc {
                size: Size {
                    width: 64,
                    height: 64,
                },
                format: Format::Rgba8Unorm,
                usage: TextureUsage::RENDER_ATTACHMENT,
                samples: SampleCount::One,
                layers: 0,
            },
        ),
        Command::CreateTextureView(view, tex),
        Command::CreateBuffer(
            buf,
            BufferDesc {
                size: 256 * 64 * 4,
                usage: BufferUsage::STORAGE | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateShaderModule(sm, shader, Capabilities::default()),
        Command::CreateBindGroupLayout(
            bgl,
            vec![BindingLayout {
                binding: 0,
                visibility: Stages::Compute,
                kind: BindingKind::StorageReadWrite,
            }],
        ),
        Command::CreateBindGroup(
            bg,
            bgl,
            vec![Binding {
                binding: 0,
                resource: BindingResource::Buffer(buf, 0, 256 * 64 * 4),
            }],
        ),
        Command::CreatePipelineLayout(pl, vec![bgl]),
        Command::CreateComputePipeline(
            cp,
            ComputePipelineDesc {
                layout: pl,
                shader: sm,
                entry,
            },
        ),
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view,
                resolve: None,
                load: ColorLoad::Clear([
                    Scalar::new(0.1),
                    Scalar::new(0.2),
                    Scalar::new(0.3),
                    Scalar::new(1.0),
                ]),
                store: Store::Store,
            }],
            depth: None,
            reads: vec![],
            pass: render_pass_id,
        }),
        Command::EndRenderPass,
    ];
    if split_with_write {
        commands.push(Command::WriteBuffer {
            buffer: buf,
            offset: 0,
            bytes: zero_word,
        });
    }
    commands.extend([
        Command::BeginComputePass(ComputePassDesc {
            reads: vec![],
            writes: vec![],
            pass: compute_pass_id,
        }),
        Command::SetComputePipeline(cp),
        Command::SetComputeBindGroup(0, bg),
        Command::DispatchWorkgroups(256, 1, 1),
        Command::EndComputePass,
    ]);
    Frame { commands, bytes }
}

fn check_pass_timestamps(
    device: &mut WgpuDevice,
    split_with_write: bool,
) -> Result<Vec<(u32, Option<u64>)>, String> {
    let frame = build_timed_frame(7, 11, split_with_write);
    let sub = SubmissionId(1);
    device.submit(sub, &frame);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut committed = false;
    let mut times: Vec<(u32, Option<u64>)> = Vec::new();
    while !committed || device.pending() {
        for reply in device.poll() {
            if reply.submission != sub || reply.generation != device.generation() {
                return Err(format!("wrong reply identity: {reply:?}"));
            }
            match reply.body {
                ReplyBody::Committed => committed = true,
                ReplyBody::PassTime { pass, nanos } => times.push((pass, nanos)),
                ReplyBody::Fault { reason, .. } => return Err(format!("GPU fault: {reason}")),
                ReplyBody::Refused(r) => return Err(format!("submission refused: {r:?}")),
                _ => {}
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for PassTime replies (committed={committed}, pending={}, got={times:?})",
                device.pending()
            ));
        }
        std::thread::yield_now();
    }
    if device.pending() {
        return Err("device remained pending after draining all timestamp replies".into());
    }
    let ids: Vec<u32> = times.iter().map(|(p, _)| *p).collect();
    if ids != [7, 11] {
        return Err(format!(
            "unexpected PassTime ids/order: got {ids:?}, want [7, 11]"
        ));
    }
    for (pass, nanos) in &times {
        if nanos.is_none() {
            return Err(format!(
                "PassTime for pass {pass} missing hardware nanos: {times:?}"
            ));
        }
    }
    Ok(times)
}

#[test]
fn hardware_pass_timestamps_report_render_and_compute_nanos_batched_and_split() {
    if !adapter_supports_timestamps() {
        return;
    }
    let mut batched = pollster::block_on(WgpuDevice::new(Capabilities::TIMESTAMP_QUERIES))
        .expect("adapter supports TIMESTAMP_QUERY");
    let batched_times = check_pass_timestamps(&mut batched, false).unwrap();
    assert_eq!(batched_times.len(), 2);

    // Multi-encoder frame split by an intervening WriteBuffer must still resolve both passes.
    let mut split = pollster::block_on(WgpuDevice::new(Capabilities::TIMESTAMP_QUERIES))
        .expect("adapter supports TIMESTAMP_QUERY");
    let split_times = check_pass_timestamps(&mut split, true).unwrap();
    assert_eq!(split_times.len(), 2);

    // Zero-pass frame with TIMESTAMP_QUERIES enabled commits cleanly without pending timers.
    let mut empty = pollster::block_on(WgpuDevice::new(Capabilities::TIMESTAMP_QUERIES))
        .expect("adapter supports TIMESTAMP_QUERY");
    empty.submit(
        SubmissionId(1),
        &Frame {
            commands: vec![],
            bytes: vec![],
        },
    );
    let mut saw_commit = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !saw_commit || empty.pending() {
        for r in empty.poll() {
            if matches!(r.body, ReplyBody::Committed) {
                saw_commit = true;
            }
            assert!(!matches!(r.body, ReplyBody::PassTime { .. }));
        }
        assert!(Instant::now() < deadline);
    }
    assert!(!empty.pending());
}

#[test]
fn omitted_timestamp_capability_keeps_sync_none_render_and_silent_compute() {
    let mut device =
        pollster::block_on(WgpuDevice::new(Capabilities::default())).expect("default WgpuDevice");
    let frame = build_timed_frame(7, 11, false);
    device.submit(SubmissionId(1), &frame);
    let mut times = Vec::new();
    let mut committed = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !committed || device.pending() {
        for r in device.poll() {
            match r.body {
                ReplyBody::PassTime { pass, nanos } => {
                    assert!(!committed, "default PassTime must arrive before Committed");
                    times.push((pass, nanos));
                }
                ReplyBody::Committed => committed = true,
                ReplyBody::Fault { reason, .. } => panic!("GPU fault: {reason}"),
                ReplyBody::Refused(r) => panic!("refused: {r:?}"),
                _ => {}
            }
        }
        assert!(Instant::now() < deadline);
    }
    assert_eq!(times, vec![(7, None)]);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_dropped_timestamps_are_refused() {
    if !adapter_supports_timestamps() {
        return;
    }
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::TIMESTAMP_QUERIES))
        .expect("adapter supports TIMESTAMP_QUERY");
    device.seed_drop_timestamps(true);
    let error = check_pass_timestamps(&mut device, false)
        .expect_err("seeded dropped timestamps must fail hardware PassTime acceptance");
    assert!(
        error.contains("missing hardware nanos"),
        "refused for another reason: {error}"
    );
}
