//! Pass batching and parallel render pipeline compilation checks on `exact-gpu-wgpu`.
#![cfg(not(target_arch = "wasm32"))]

use exact_gpu_device::*;
use exact_gpu_wgpu::WgpuDevice;

fn push_bytes(frame: &mut Frame, bytes: &[u8]) -> ByteRange {
    let offset = frame.bytes.len() as u32;
    frame.bytes.extend_from_slice(bytes);
    ByteRange {
        offset,
        length: bytes.len() as u32,
    }
}

fn h<K>(i: u32) -> Handle<K> {
    Handle::new(i, 1)
}

fn drain(dev: &mut WgpuDevice) -> Vec<Reply> {
    let mut out = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        out.extend(dev.poll());
        if !dev.pending() {
            return out;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for device replies"
        );
        std::thread::yield_now();
    }
}

fn color_shader() -> &'static str {
    r#"
@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(pos[i], 0.0, 1.0);
}
@fragment
fn fs_red() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }
@fragment
fn fs_green() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 1.0, 0.0, 1.0); }
@fragment
fn fs_blue() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 0.0, 1.0, 1.0); }
@fragment
fn fs_white() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 1.0, 1.0, 1.0); }
@fragment
fn fs_bad_u32() -> @location(0) vec4<u32> { return vec4<u32>(1u, 0u, 0u, 1u); }
"#
}

fn uniform_color_shader() -> &'static str {
    r#"
@group(0) @binding(0) var<uniform> tint: vec4<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(pos[i], 0.0, 1.0);
}
@fragment
fn fs_tint() -> @location(0) vec4<f32> { return tint; }
"#
}

fn compute_fill_shader() -> &'static str {
    r#"
@group(0) @binding(0) var<storage, read_write> out_color: vec4<f32>;

@compute @workgroup_size(1)
fn cs_main() {
    out_color = vec4<f32>(1.0, 0.0, 0.0, 1.0);
}
"#
}

fn pipeline_desc(
    layout: Handle<PipelineLayout>,
    shader: Handle<ShaderModule>,
    vs: ByteRange,
    fs: ByteRange,
) -> PipelineDesc {
    PipelineDesc {
        layout,
        shader,
        vertex_entry: vs,
        fragment_entry: Some(fs),
        vertices: vec![],
        topology: Topology::TriangleList,
        strip_index: None,
        front: FrontFace::Ccw,
        cull: Cull::None,
        targets: vec![ColorTarget {
            format: Format::Rgba8Unorm,
            blend: None,
            write_mask: 15,
        }],
        depth: None,
        samples: SampleCount::One,
    }
}

fn render_pass(pass: u32, view: Handle<TextureView>) -> PassDesc {
    PassDesc {
        colors: vec![ColorAttachment {
            view,
            resolve: None,
            load: ColorLoad::Clear([
                Scalar::new(0.0),
                Scalar::new(0.0),
                Scalar::new(0.0),
                Scalar::new(1.0),
            ]),
            store: Store::Store,
        }],
        depth: None,
        reads: vec![],
        pass,
    }
}

fn build_mixed_batch_frame() -> Frame {
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let color_wgsl = push_bytes(&mut frame, color_shader().as_bytes());
    let uniform_wgsl = push_bytes(&mut frame, uniform_color_shader().as_bytes());
    let compute_wgsl = push_bytes(&mut frame, compute_fill_shader().as_bytes());
    let vs = push_bytes(&mut frame, b"vs_main");
    let fs_tint = push_bytes(&mut frame, b"fs_tint");
    let fs_g = push_bytes(&mut frame, b"fs_green");
    let fs_b = push_bytes(&mut frame, b"fs_blue");
    let fs_w = push_bytes(&mut frame, b"fs_white");
    let cs = push_bytes(&mut frame, b"cs_main");

    for idx in 0..3u32 {
        frame.commands.push(Command::CreateTexture(
            h(idx),
            TextureDesc {
                size: Size {
                    width: 2,
                    height: 2,
                },
                format: Format::Rgba8Unorm,
                usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        ));
        frame
            .commands
            .push(Command::CreateTextureView(h(idx), h(idx)));
    }
    frame.commands.extend([
        Command::CreateBuffer(
            h(0),
            BufferDesc {
                size: 16,
                usage: BufferUsage::STORAGE | BufferUsage::UNIFORM | BufferUsage::COPY_SRC,
            },
        ),
        Command::CreateShaderModule(h(0), color_wgsl, Capabilities::default()),
        Command::CreateShaderModule(h(1), uniform_wgsl, Capabilities::default()),
        Command::CreateShaderModule(h(2), compute_wgsl, Capabilities::default()),
        Command::CreateBindGroupLayout(
            h(0),
            vec![BindingLayout {
                binding: 0,
                visibility: Stages::Compute,
                kind: BindingKind::StorageReadWrite,
            }],
        ),
        Command::CreateBindGroupLayout(
            h(1),
            vec![BindingLayout {
                binding: 0,
                visibility: Stages::Fragment,
                kind: BindingKind::Uniform,
            }],
        ),
        Command::CreateBindGroup(
            h(0),
            h(0),
            vec![Binding {
                binding: 0,
                resource: BindingResource::Buffer(h(0), 0, 16),
            }],
        ),
        Command::CreateBindGroup(
            h(1),
            h(1),
            vec![Binding {
                binding: 0,
                resource: BindingResource::Buffer(h(0), 0, 16),
            }],
        ),
        Command::CreatePipelineLayout(h(0), vec![]),
        Command::CreatePipelineLayout(h(1), vec![h(1)]),
        Command::CreatePipelineLayout(h(2), vec![h(0)]),
        Command::CreateComputePipeline(
            h(0),
            ComputePipelineDesc {
                layout: h(2),
                shader: h(2),
                entry: cs,
            },
        ),
        Command::CreateRenderPipeline(h(0), pipeline_desc(h(1), h(1), vs, fs_tint)),
        Command::CreateRenderPipeline(h(1), pipeline_desc(h(0), h(0), vs, fs_g)),
        Command::CreateRenderPipeline(h(2), pipeline_desc(h(0), h(0), vs, fs_b)),
        Command::CreateRenderPipeline(h(3), pipeline_desc(h(0), h(0), vs, fs_w)),
        // Compute writes red into h(0), temp bind group is destroyed, then three render passes run.
        Command::BeginComputePass(ComputePassDesc {
            reads: vec![],
            writes: vec![],
            pass: 0,
        }),
        Command::SetComputePipeline(h(0)),
        Command::SetComputeBindGroup(0, h(0)),
        Command::DispatchWorkgroups(1, 1, 1),
        Command::EndComputePass,
        Command::Destroy(Kind::BindGroup, h(0)),
        Command::BeginRenderPass(render_pass(1, h(0))),
        Command::SetPipeline(h(0)),
        Command::SetBindGroup(0, h(1)),
        Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        Command::EndRenderPass,
        Command::BeginRenderPass(render_pass(2, h(1))),
        Command::SetPipeline(h(1)),
        Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        Command::EndRenderPass,
        Command::BeginRenderPass(render_pass(3, h(2))),
        Command::SetPipeline(h(2)),
        Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        Command::EndRenderPass,
        Command::ReadTexture {
            texture: h(0),
            into: 10,
        },
        Command::ReadTexture {
            texture: h(1),
            into: 11,
        },
        Command::ReadTexture {
            texture: h(2),
            into: 12,
        },
        Command::ReadBuffer {
            buffer: h(0),
            offset: 0,
            size: 16,
            into: 13,
        },
    ]);
    frame
}

fn verify_mixed_batch_replies(replies: &[Reply]) -> Result<(), String> {
    for r in replies {
        match &r.body {
            ReplyBody::Fault { reason, .. } => return Err(format!("unexpected fault: {reason}")),
            ReplyBody::Refused(e) => {
                return Err(format!(
                    "unexpected refusal at {}: {}",
                    e.command_index, e.reason
                ));
            }
            _ => {}
        }
    }
    let ready: Vec<u32> = replies
        .iter()
        .filter_map(|r| match r.body {
            ReplyBody::PipelineReady(handle) => Some(handle.index),
            _ => None,
        })
        .collect();
    if ready != vec![0, 1, 2, 3] {
        return Err(format!("unexpected PipelineReady order: {ready:?}"));
    }
    let committed_pos = replies
        .iter()
        .position(|r| matches!(r.body, ReplyBody::Committed))
        .ok_or_else(|| "missing Committed reply".to_string())?;
    let mut pass_ids = Vec::new();
    for (idx, r) in replies.iter().enumerate() {
        if let ReplyBody::PassTime { pass, .. } = r.body {
            if idx >= committed_pos {
                return Err(format!("PassTime {pass} arrived after Committed"));
            }
            pass_ids.push(pass);
        }
    }
    if pass_ids != vec![1, 2, 3] {
        return Err(format!("unexpected PassTime order: {pass_ids:?}"));
    }
    for (id, expected) in [
        (10u64, [255u8, 0, 0, 255]),
        (11u64, [0, 255, 0, 255]),
        (12u64, [0, 0, 255, 255]),
    ] {
        let bytes = replies
            .iter()
            .find_map(|r| match &r.body {
                ReplyBody::Readback { id: got, bytes, .. } if *got == id => Some(bytes.as_slice()),
                _ => None,
            })
            .ok_or_else(|| format!("missing texture readback {id}"))?;
        if bytes[..4] != expected {
            return Err(format!(
                "readback {id} got {:?}, expected {expected:?}",
                &bytes[..4]
            ));
        }
    }
    let buf = replies
        .iter()
        .find_map(|r| match &r.body {
            ReplyBody::BufferReadback { id: 13, bytes } => Some(bytes.as_slice()),
            _ => None,
        })
        .ok_or_else(|| "missing buffer readback 13".to_string())?;
    let expected_buf: Vec<u8> = [1.0f32, 0.0, 0.0, 1.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    if buf != expected_buf.as_slice() {
        return Err(format!("buffer readback mismatch: {buf:?}"));
    }
    Ok(())
}

#[test]
fn seeded_wgsl_errors_name_the_refused_module_and_source_position() {
    let mut dev = match pollster::block_on(WgpuDevice::new(Capabilities::default())) {
        Ok(dev) => dev,
        Err(e) if pollster::block_on(exact_gpu_wgpu::find_adapter()).is_none() => {
            eprintln!(
                "NOT RUN: seeded_wgsl_errors_name_the_refused_module_and_source_position: {e}"
            );
            return;
        }
        Err(e) => panic!("could not open the available GPU: {e}"),
    };
    for (index, source, label, detail) in [
        (
            2,
            "@compute @workgroup_size(1)\r\nfn cs_main() {\r\n    /*水🌊*/ let active = true;\r\n}",
            "module 2:3:16",
            "reserved",
        ),
        (
            0,
            "@fragment fn fs_red() -> @location(0) vec4f {\n    return missing_color;\n}",
            "module 0:2:12",
            "missing_color",
        ),
        (
            2,
            "@compute @workgroup_size(0)\nfn cs_main() {}",
            "module 2: Shader validation error",
            "Workgroup size is out of range",
        ),
    ] {
        let mut frame = build_mixed_batch_frame();
        let bytes = push_bytes(&mut frame, source.as_bytes());
        let at = frame
            .commands
            .iter()
            .position(
                |c| matches!(c, Command::CreateShaderModule(handle, ..) if *handle == h(index)),
            )
            .unwrap();
        frame.commands[at] = Command::CreateShaderModule(h(index), bytes, Capabilities::default());
        let id = SubmissionId(41 + at as u64);
        dev.submit(id, &frame);
        let replies = drain(&mut dev);
        assert_eq!(replies.len(), 1, "{replies:?}");
        let reply = &replies[0];
        assert_eq!((reply.submission, reply.generation), (id, 1));
        let ReplyBody::Refused(r) = &reply.body else {
            panic!("expected a single refusal, got {replies:?}");
        };
        assert_eq!(r.command_index as usize, at);
        assert!(r.reason.contains(&format!("WGSL {label}")), "{r:?}");
        assert!(
            r.reason.contains(detail) && r.reason.contains("fix:"),
            "{r:?}"
        );
        assert!(!r.reason.contains("get_compilation_info"), "{r:?}");
    }
}

#[test]
fn batched_compute_destroy_and_render_passes_produce_expected_readbacks() {
    let Ok(mut dev) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        eprintln!("NOT RUN: batched_compute_destroy_and_render_passes: no adapter");
        return;
    };
    let frame = build_mixed_batch_frame();
    dev.submit_with_shader_origin(SubmissionId(1), &frame, &|_| {
        panic!("successful compilation looked up a diagnostic label")
    });
    let replies = drain(&mut dev);
    verify_mixed_batch_replies(&replies).expect("mixed batch replies");
}

fn run_write_buffer_barrier_frame(dev: &mut WgpuDevice) {
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let wgsl = push_bytes(&mut frame, uniform_color_shader().as_bytes());
    let vs = push_bytes(&mut frame, b"vs_main");
    let fs = push_bytes(&mut frame, b"fs_tint");
    let red_bytes: Vec<u8> = [1.0f32, 0.0, 0.0, 1.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let green_bytes: Vec<u8> = [0.0f32, 1.0, 0.0, 1.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let red = push_bytes(&mut frame, &red_bytes);
    let green = push_bytes(&mut frame, &green_bytes);

    for idx in 0..2u32 {
        frame.commands.push(Command::CreateTexture(
            h(idx),
            TextureDesc {
                size: Size {
                    width: 2,
                    height: 2,
                },
                format: Format::Rgba8Unorm,
                usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        ));
        frame
            .commands
            .push(Command::CreateTextureView(h(idx), h(idx)));
    }
    frame.commands.extend([
        Command::CreateBuffer(
            h(0),
            BufferDesc {
                size: 16,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateShaderModule(h(0), wgsl, Capabilities::default()),
        Command::CreateBindGroupLayout(
            h(0),
            vec![BindingLayout {
                binding: 0,
                visibility: Stages::Fragment,
                kind: BindingKind::Uniform,
            }],
        ),
        Command::CreateBindGroup(
            h(0),
            h(0),
            vec![Binding {
                binding: 0,
                resource: BindingResource::Buffer(h(0), 0, 16),
            }],
        ),
        Command::CreatePipelineLayout(h(0), vec![h(0)]),
        Command::CreateRenderPipeline(h(0), pipeline_desc(h(0), h(0), vs, fs)),
        Command::WriteBuffer {
            buffer: h(0),
            offset: 0,
            bytes: red,
        },
        Command::BeginRenderPass(render_pass(0, h(0))),
        Command::SetPipeline(h(0)),
        Command::SetBindGroup(0, h(0)),
        Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        Command::EndRenderPass,
        Command::WriteBuffer {
            buffer: h(0),
            offset: 0,
            bytes: green,
        },
        Command::BeginRenderPass(render_pass(1, h(1))),
        Command::SetPipeline(h(0)),
        Command::SetBindGroup(0, h(0)),
        Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        Command::EndRenderPass,
        Command::ReadTexture {
            texture: h(0),
            into: 20,
        },
        Command::ReadTexture {
            texture: h(1),
            into: 21,
        },
    ]);
    dev.submit(SubmissionId(1), &frame);
    let replies = drain(dev);
    for (id, expected) in [(20u64, [255u8, 0, 0, 255]), (21u64, [0, 255, 0, 255])] {
        let bytes = replies
            .iter()
            .find_map(|r| match &r.body {
                ReplyBody::Readback { id: got, bytes, .. } if *got == id => Some(bytes.as_slice()),
                _ => None,
            })
            .expect("readback present");
        assert_eq!(&bytes[..4], &expected, "write-buffer barrier readback {id}");
    }
}

#[test]
fn intervening_write_buffer_flushes_open_pass_encoder() {
    let Ok(mut dev) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        eprintln!("NOT RUN: intervening_write_buffer_flushes_open_pass_encoder: no adapter");
        return;
    };
    run_write_buffer_barrier_frame(&mut dev);
}

#[cfg(debug_assertions)]
fn check_batching_law(seed_unbatched: bool, seed_serial: bool) -> Result<(), String> {
    let mut dev = pollster::block_on(WgpuDevice::new(Capabilities::default()))?;
    dev.seed_unbatched_passes(seed_unbatched);
    dev.seed_serial_pipelines(seed_serial);
    let frame = build_mixed_batch_frame();
    dev.submit(SubmissionId(1), &frame);
    let replies = drain(&mut dev);
    verify_mixed_batch_replies(&replies)?;
    if dev.pass_submits() != 1 {
        return Err(format!(
            "pass_submits was {}, expected 1 for batched compute + destroy + render passes",
            dev.pass_submits()
        ));
    }
    if dev.parallel_pipeline_batches() != 1 {
        return Err(format!(
            "parallel_pipeline_batches was {}, expected 1 for multi-pipeline frame",
            dev.parallel_pipeline_batches()
        ));
    }
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn consecutive_passes_and_pipelines_meet_batching_law() {
    let Ok(mut barrier_dev) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        eprintln!("NOT RUN: consecutive_passes_and_pipelines_meet_batching_law: no adapter");
        return;
    };
    check_batching_law(false, false).expect("clean batching law");
    run_write_buffer_barrier_frame(&mut barrier_dev);
    assert_eq!(
        barrier_dev.pass_submits(),
        2,
        "WriteBuffer between two passes must flush the first encoder before the write"
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_unbatched_passes_and_serial_pipelines_are_refused() {
    if pollster::block_on(WgpuDevice::new(Capabilities::default())).is_err() {
        eprintln!("NOT RUN: seeded_unbatched_passes_and_serial_pipelines_are_refused: no adapter");
        return;
    }
    let unbatched = check_batching_law(true, false)
        .expect_err("seeded unbatched passes must fail the batching law");
    assert!(
        unbatched.contains("pass_submits"),
        "expected pass_submits failure, got: {unbatched}"
    );
    let serial = check_batching_law(false, true)
        .expect_err("seeded serial pipelines must fail the batching law");
    assert!(
        serial.contains("parallel_pipeline_batches"),
        "expected parallel_pipeline_batches failure, got: {serial}"
    );
}

#[test]
fn parallel_pipeline_batch_refuses_wgpu_validation_error_with_exact_index() {
    let Ok(mut dev) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        eprintln!("NOT RUN: parallel_pipeline_batch_refuses_wgpu_validation_error: no adapter");
        return;
    };
    // Commit a baseline resource first to verify refusal does not discard prior state.
    let mut setup = Frame {
        commands: vec![Command::CreateBuffer(
            h(99),
            BufferDesc {
                size: 16,
                usage: BufferUsage::COPY_DST | BufferUsage::COPY_SRC,
            },
        )],
        bytes: Vec::new(),
    };
    let seed = push_bytes(&mut setup, &[7u8; 16]);
    setup.commands.push(Command::WriteBuffer {
        buffer: h(99),
        offset: 0,
        bytes: seed,
    });
    dev.submit(SubmissionId(1), &setup);
    let setup_replies = drain(&mut dev);
    assert!(
        setup_replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );

    // Pipeline h(1) at command index 3 returns vec4<u32> into Rgba8Unorm: passes shared validation
    // and fails inside wgpu::Device::create_render_pipeline on a parallel worker thread.
    let mut bad = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let wgsl = push_bytes(&mut bad, color_shader().as_bytes());
    let vs = push_bytes(&mut bad, b"vs_main");
    let fs_r = push_bytes(&mut bad, b"fs_red");
    let fs_bad = push_bytes(&mut bad, b"fs_bad_u32");
    bad.commands.extend([
        Command::CreateShaderModule(h(0), wgsl, Capabilities::default()),
        Command::CreatePipelineLayout(h(0), vec![]),
        Command::CreateRenderPipeline(h(0), pipeline_desc(h(0), h(0), vs, fs_r)),
        Command::CreateRenderPipeline(h(1), pipeline_desc(h(0), h(0), vs, fs_bad)),
    ]);

    dev.submit(SubmissionId(2), &bad);
    let replies = drain(&mut dev);
    assert!(
        !replies.iter().any(|r| matches!(
            r.body,
            ReplyBody::Fault { .. } | ReplyBody::Committed | ReplyBody::PipelineReady(_)
        )),
        "refused parallel batch must not emit Fault, Committed, or PipelineReady: {replies:?}"
    );
    let refused = replies
        .iter()
        .find_map(|r| match &r.body {
            ReplyBody::Refused(e) => Some(e),
            _ => None,
        })
        .expect("Refused reply present");
    assert_eq!(
        refused.command_index, 3,
        "refusal must attribute exact failing pipeline command index: {refused:?}"
    );
    assert!(
        refused.reason.contains("wgpu validation")
            && refused
                .reason
                .contains("fix: repair this command's descriptor"),
        "failure must come from worker-thread wgpu error scope: {refused:?}"
    );

    // Refused handles are rolled back and reusable while baseline h(99) remains intact.
    let mut reuse = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let wgsl = push_bytes(&mut reuse, color_shader().as_bytes());
    let vs = push_bytes(&mut reuse, b"vs_main");
    let fs_r = push_bytes(&mut reuse, b"fs_red");
    reuse.commands.extend([
        Command::CreateShaderModule(h(0), wgsl, Capabilities::default()),
        Command::CreatePipelineLayout(h(0), vec![]),
        Command::CreateRenderPipeline(h(0), pipeline_desc(h(0), h(0), vs, fs_r)),
        Command::ReadBuffer {
            buffer: h(99),
            offset: 0,
            size: 16,
            into: 99,
        },
    ]);
    dev.submit(SubmissionId(3), &reuse);
    let replies = drain(&mut dev);
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed)),
        "handles from refused batch must remain reusable: {replies:?}"
    );
    let intact = replies.iter().find_map(|r| match &r.body {
        ReplyBody::BufferReadback { id: 99, bytes } => Some(bytes.as_slice()),
        _ => None,
    });
    assert_eq!(intact, Some([7u8; 16].as_slice()));

    // Stress parallel pipeline batches with 8 pipelines (mixing valid and invalid) across
    // repeated submissions to verify device-wide error scopes never race, leak uncaptured
    // Faults, or misattribute the earliest failing `command_index`.
    for round in 0..8u64 {
        let mut stress = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        let wgsl = push_bytes(&mut stress, color_shader().as_bytes());
        let vs = push_bytes(&mut stress, b"vs_main");
        let fs_r = push_bytes(&mut stress, b"fs_red");
        let fs_bad = push_bytes(&mut stress, b"fs_bad_u32");
        let base = 200 + (round as u32) * 16;
        stress.commands.extend([
            Command::CreateShaderModule(h(base), wgsl, Capabilities::default()),
            Command::CreatePipelineLayout(h(base), vec![]),
        ]);
        let bad_slot = (round as u32) % 6 + 1;
        for slot in 0..8u32 {
            let fs = if slot == bad_slot || slot == 7 {
                fs_bad
            } else {
                fs_r
            };
            stress.commands.push(Command::CreateRenderPipeline(
                h(base + slot),
                pipeline_desc(h(base), h(base), vs, fs),
            ));
        }
        dev.submit(SubmissionId(10 + round), &stress);
        let replies = drain(&mut dev);
        assert!(
            !replies.iter().any(|r| matches!(
                r.body,
                ReplyBody::Fault { .. } | ReplyBody::Committed | ReplyBody::PipelineReady(_)
            )),
            "round {round} leaked Fault/Committed/PipelineReady: {replies:?}"
        );
        let refused = replies
            .iter()
            .find_map(|r| match &r.body {
                ReplyBody::Refused(e) => Some(e),
                _ => None,
            })
            .expect("Refused reply present");
        assert_eq!(
            refused.command_index,
            2 + bad_slot,
            "round {round} must attribute earliest failing command index"
        );
    }
}

#[test]
fn batched_pass_validation_fault_reports_scoped_submission_and_command_index() {
    let Ok(mut dev) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        eprintln!("NOT RUN: batched_pass_validation_fault: no adapter");
        return;
    };

    // Setup texture + valid pipeline once.
    let mut setup = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let wgsl = push_bytes(&mut setup, color_shader().as_bytes());
    let vs = push_bytes(&mut setup, b"vs_main");
    let fs_r = push_bytes(&mut setup, b"fs_red");
    setup.commands.extend([
        Command::CreateTexture(
            h(0),
            TextureDesc {
                size: Size {
                    width: 2,
                    height: 2,
                },
                format: Format::Rgba8Unorm,
                usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        ),
        Command::CreateTextureView(h(0), h(0)),
        Command::CreateShaderModule(h(0), wgsl, Capabilities::default()),
        Command::CreatePipelineLayout(h(0), vec![]),
        Command::CreateRenderPipeline(h(0), pipeline_desc(h(0), h(0), vs, fs_r)),
    ]);
    dev.submit(SubmissionId(1), &setup);
    let _ = drain(&mut dev);

    // Case A: trailing batched pass with out-of-bounds viewport (fails in CommandEncoder::finish).
    let trailing = Frame {
        commands: vec![
            Command::BeginRenderPass(render_pass(0, h(0))),
            Command::SetPipeline(h(0)),
            Command::SetViewport(Viewport {
                x: Scalar::new(0.0),
                y: Scalar::new(0.0),
                width: Scalar::new(16384.0),
                height: Scalar::new(16384.0),
                min_depth: Scalar::new(0.0),
                max_depth: Scalar::new(1.0),
            }),
            Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
            Command::EndRenderPass,
        ],
        bytes: Vec::new(),
    };
    dev.submit(SubmissionId(2), &trailing);
    let replies = drain(&mut dev);
    let fault = replies
        .iter()
        .find_map(|r| match &r.body {
            ReplyBody::Fault { command_index, .. } => Some((r.submission, *command_index)),
            _ => None,
        })
        .expect("trailing pass finish error must report scoped Fault");
    assert_eq!(
        fault,
        (SubmissionId(2), Some(0)),
        "trailing pass fault must attribute submission and pass start, not uncaptured (0, None)"
    );

    // Case B: failing pass flushed before a following ReadTexture must still report pass index 0.
    let followed = Frame {
        commands: vec![
            Command::BeginRenderPass(render_pass(0, h(0))),
            Command::SetPipeline(h(0)),
            Command::SetViewport(Viewport {
                x: Scalar::new(0.0),
                y: Scalar::new(0.0),
                width: Scalar::new(16384.0),
                height: Scalar::new(16384.0),
                min_depth: Scalar::new(0.0),
                max_depth: Scalar::new(1.0),
            }),
            Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
            Command::EndRenderPass,
            Command::ReadTexture {
                texture: h(0),
                into: 50,
            },
        ],
        bytes: Vec::new(),
    };
    dev.submit(SubmissionId(3), &followed);
    let replies = drain(&mut dev);
    let faults: Vec<_> = replies
        .iter()
        .filter_map(|r| match &r.body {
            ReplyBody::Fault { command_index, .. } => Some((r.submission, *command_index)),
            _ => None,
        })
        .collect();
    assert!(
        faults.contains(&(SubmissionId(3), Some(0))),
        "flushed pass fault must attribute pass start 0, not following ReadTexture index 5: {faults:?}"
    );
    assert!(
        !faults
            .iter()
            .any(|&(sub, idx)| sub == SubmissionId(0) || idx == Some(5)),
        "flushed pass fault must not escape uncaptured or blame following ReadTexture: {faults:?}"
    );
}
