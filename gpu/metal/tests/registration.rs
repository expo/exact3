#![cfg(target_os = "macos")]

use exact_gpu_bake::bake_metal;
use exact_gpu_device::*;
use exact_gpu_manifest::{BakedMetalVariant, MetalMathMode, MetalTarget};
use exact_gpu_metal::MetalDevice;

const WGSL: &str = "
@vertex fn vs(@location(0) x: f32) -> @builtin(position) vec4f {
    return vec4f(x, 0.0, 0.0, 1.0);
}
@fragment fn fs() -> @location(0) vec4f { return vec4f(1.0); }
";

fn layout(stride: u64) -> VertexLayout {
    VertexLayout {
        stride,
        step: VertexStep::Vertex,
        attributes: vec![VertexAttribute {
            format: VertexFormat::Float32,
            offset: 0,
            location: 0,
        }],
    }
}

fn bake(source: &str, stride: u64) -> BakedMetalVariant {
    bake_metal(
        source,
        &[layout(stride)],
        MetalTarget::MacOs,
        MetalMathMode::DefaultFast,
    )
    .unwrap()
}

fn submit(device: &mut MetalDevice, key: ShaderKey, pipeline: bool) -> Vec<ReplyBody> {
    let shader = Handle::new(0, 1);
    let layout_handle = Handle::new(0, 1);
    let mut frame = Frame {
        commands: vec![Command::CreateBakedShaderModule(
            shader,
            key,
            Capabilities::default(),
        )],
        bytes: b"vsfs".to_vec(),
    };
    if pipeline {
        frame.commands.extend([
            Command::CreatePipelineLayout(layout_handle, vec![]),
            Command::CreateRenderPipeline(
                Handle::new(0, 1),
                PipelineDesc {
                    layout: layout_handle,
                    shader,
                    vertex_entry: ByteRange {
                        offset: 0,
                        length: 2,
                    },
                    fragment_entry: Some(ByteRange {
                        offset: 2,
                        length: 2,
                    }),
                    vertices: vec![layout(4)],
                    targets: vec![ColorTarget {
                        format: Format::Rgba8Unorm,
                        blend: None,
                        write_mask: 15,
                    }],
                    depth: None,
                    topology: Topology::TriangleList,
                    strip_index: None,
                    samples: SampleCount::One,
                    cull: Cull::None,
                    front: FrontFace::Ccw,
                },
            ),
        ]);
    }
    device.submit(SubmissionId(1), &frame);
    device.poll().into_iter().map(|r| r.body).collect()
}

#[test]
fn seeded_conflicting_reflections_refuse_the_whole_registration_batch() {
    let old = bake(WGSL, 4);
    let other_layout = bake(WGSL, 8);
    assert_eq!(old.reflection, other_layout.reflection);
    assert_ne!(old.vertex_layouts_hash, other_layout.vertex_layouts_hash);

    let mut conflicting = other_layout.clone();
    conflicting
        .reflection
        .entries
        .iter_mut()
        .find(|e| e.stage == Stages::Vertex)
        .unwrap()
        .vertex_inputs
        .push(1);
    let conflicting = BakedMetalVariant::new(
        conflicting.vertex_layouts_hash,
        conflicting.abi,
        conflicting.reflection,
        conflicting.stages,
        conflicting.metallib,
    );
    conflicting.verify(MetalTarget::MacOs, 31, 31, 16).unwrap();

    let unrelated = bake(&WGSL.replace("vec4f(1.0)", "vec4f(0.5)"), 4);
    assert_ne!(old.key, unrelated.key);
    let unrelated_key = unrelated.key;
    let mut device = MetalDevice::new(Capabilities::default()).unwrap();
    let check_conflict = |device: &mut MetalDevice, variants| {
        let error = device.register_shaders(variants).unwrap_err();
        assert!(
            error.contains("conflicting Metal shader reflection"),
            "{error}"
        );
        assert!(matches!(&submit(device, unrelated_key, false)[..],
            [ReplyBody::Refused(r)] if r.reason.contains("unknown baked shader key")));
    };

    check_conflict(
        &mut device,
        vec![unrelated.clone(), old.clone(), conflicting.clone()],
    );
    assert!(matches!(&submit(&mut device, old.key, false)[..],
        [ReplyBody::Refused(r)] if r.reason.contains("unknown baked shader key")));
    device
        .register_shaders(vec![old.clone(), other_layout])
        .unwrap();
    check_conflict(&mut device, vec![unrelated, conflicting]);
    assert!(submit(&mut device, old.key, true).contains(&ReplyBody::Committed));
}

#[test]
fn seeded_baked_layout_mismatch_is_refused_then_repair_commits() {
    let original = exact_gpu_web_fixture::scene(1);
    let recording =
        exact_gpu_bake::rewrite_frames(&[original], MetalTarget::MacOs, MetalMathMode::DefaultFast)
            .unwrap();
    let [mut frame] = recording.frames.try_into().unwrap();
    frame
        .commands
        .retain(|c| !matches!(c, Command::Present { .. } | Command::ReadTexture { .. }));
    let mut wrong = frame.clone();
    let mut changed = [0, 0];
    for command in &mut wrong.commands {
        match command {
            Command::CreateBindGroupLayout(_, entries) => {
                for binding in entries {
                    if binding.binding == 0 {
                        binding.binding = 1;
                        changed[0] += 1;
                    }
                }
            }
            Command::CreateBindGroup(_, _, entries) => {
                for binding in entries {
                    if binding.binding == 0 {
                        binding.binding = 1;
                        changed[1] += 1;
                    }
                }
            }
            _ => {}
        }
    }
    assert_eq!(changed, [1, 1]);
    let mut device = MetalDevice::new(Capabilities::default()).unwrap();
    device.register_shaders(recording.metal_variants).unwrap();
    device.submit(SubmissionId(1), &wrong);
    let replies = device.poll();
    assert!(
        matches!(&replies[..], [Reply {body: ReplyBody::Refused(r), ..}]
        if r.reason.starts_with("baked shader binding")),
        "{replies:?}"
    );
    device.submit(SubmissionId(2), &frame);
    let replies = device.poll();
    assert!(
        replies
            .iter()
            .any(|r| r.submission == SubmissionId(2) && r.body == ReplyBody::Committed),
        "{replies:?}"
    );
}
