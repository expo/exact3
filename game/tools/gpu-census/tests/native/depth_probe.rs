use super::draw::{Outcome, make, reference_frame, submit};
use crate::corpus::{GroupLayout, Variant};
use exact_gpu_device::*;

const TRIANGLE: &str = r#"
@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let points = array(vec2f(-1., -1.), vec2f(1., -1.), vec2f(-1., 1.));
    return vec4f(points[i], 0.5, 1.);
}
"#;

fn variant() -> Variant {
    Variant {
        desc: PipelineDesc {
            layout: Handle::new(0, 1),
            shader: Handle::new(0, 1),
            vertex_entry: ByteRange {
                offset: 0,
                length: 6,
            },
            fragment_entry: None,
            vertices: vec![],
            targets: vec![],
            depth: Some(DepthState {
                format: Format::Depth32Float,
                write: true,
                compare: Compare::Greater,
                stencil: Default::default(),
                bias_constant: 0,
                bias_slope: Scalar::new(0.),
            }),
            topology: Topology::TriangleList,
            strip_index: None,
            samples: SampleCount::Four,
            cull: Cull::None,
            front: FrontFace::Ccw,
        },
        bytes: b"vertex".to_vec(),
        layouts: [(
            [0; 32],
            GroupLayout {
                groups: vec![],
                games: Default::default(),
            },
        )]
        .into(),
        games: Default::default(),
        mounts: Default::default(),
    }
}

#[test]
fn multisampled_depth_only_draw_has_a_valid_readback() {
    let reflection = ShaderReflection {
        key: exact_gpu_manifest::shader_text_key(TRIANGLE),
        entries: vec![],
    };
    let mut draw = reference_frame(make(&variant(), &reflection, 256).frame, TRIANGLE);
    let table = ResourceTable::new(1, Capabilities::default());
    validate(&draw, &table).unwrap();
    let depth = draw
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateTexture(h, d) if d.format == Format::Depth32Float => Some(*h),
            _ => None,
        })
        .unwrap();
    let read = draw
        .commands
        .iter_mut()
        .find_map(|c| match c {
            Command::ReadTexture { texture, .. } => Some(texture),
            _ => None,
        })
        .unwrap();
    assert_ne!(*read, depth);
    *read = depth;
    let error = validate(&draw, &table).unwrap_err();
    assert_eq!(
        error.reason,
        "readback usage; fix: use a single sample COPY_SRC texture that is no array"
    );
}

#[test]
fn duplicate_depth_probe_pipeline_readiness_is_refused() {
    struct Replies(Vec<Reply>);
    impl Device for Replies {
        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }
        fn generation(&self) -> u32 {
            1
        }
        fn compiles_source(&self) -> bool {
            false
        }
        fn submit(&mut self, _: SubmissionId, _: &Frame) {}
        fn poll(&mut self) -> Vec<Reply> {
            std::mem::take(&mut self.0)
        }
    }

    let reflection = ShaderReflection {
        key: exact_gpu_manifest::shader_text_key(TRIANGLE),
        entries: vec![],
    };
    let draw = make(&variant(), &reflection, 256);
    let pipelines = draw
        .frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::CreateRenderPipeline(handle, _) => Some(*handle),
            _ => None,
        });
    let [a, b]: [_; 2] = pipelines.collect::<Vec<_>>().try_into().unwrap();
    assert_ne!(a, b);
    let replay = |second| {
        let replies = [
            ReplyBody::PipelineReady(a),
            ReplyBody::PipelineReady(second),
            ReplyBody::Committed,
            ReplyBody::Readback {
                id: 1,
                width: 4,
                height: 4,
                format: draw.colour,
                bytes: vec![17; 64],
            },
        ];
        let mut device = Replies(
            replies
                .into_iter()
                .map(|body| Reply {
                    submission: SubmissionId(1),
                    generation: 1,
                    body,
                })
                .collect(),
        );
        submit(&mut device, &draw.frame, 1)
    };
    assert!(matches!(replay(b), Ok(Outcome::Pixels(bytes)) if bytes == vec![17; 64]));
    let Err(refusal) = replay(a) else {
        panic!("accepted two readiness replies for {a:?} and none for {b:?}");
    };
    assert!(
        refusal.contains(&format!("unexpected pipeline readiness {a:?}")),
        "{refusal}"
    );
}

#[cfg(target_os = "linux")]
pub fn multisampled_depth_only_draw_resolves_written_samples_on_both_executors() {
    use super::draw::{DEPTH_PROBE, parity};
    use exact_gpu_bake::bake_vulkan;
    use exact_gpu_vulkan::VulkanDevice;
    use exact_gpu_wgpu::WgpuDevice;

    let validator = super::validator();
    let triangle = bake_vulkan(TRIANGLE, &[&[]], &validator).unwrap();
    let observation = bake_vulkan(DEPTH_PROBE, &[&[]], &validator).unwrap();
    let draw = make(&variant(), &triangle.reflection, 256);
    let mut omitted = make(&variant(), &triangle.reflection, 512).frame;
    let mut vulkan = VulkanDevice::with_validation(Default::default()).unwrap();
    // SAFETY: Both modules came directly from the pinned validator.
    unsafe {
        vulkan
            .register_shaders(vec![triangle, observation])
            .unwrap()
    };
    let mut reference =
        pollster::block_on(WgpuDevice::new_native_comparison(Default::default())).unwrap();
    let source = reference_frame(draw.frame.clone(), TRIANGLE);
    let pixels =
        |device: &mut dyn Device, frame: &Frame, id| match submit(device, frame, id).unwrap() {
            Outcome::Pixels(bytes) => bytes,
            Outcome::Refused(reason) => panic!("depth draw refused: {reason}"),
            Outcome::Committed => panic!("depth draw returned no pixels"),
        };
    let observed = pixels(&mut vulkan, &draw.frame, 1);
    let expected = pixels(&mut reference, &source, 1);
    assert_eq!(parity(&expected, &observed, draw.colour), Ok(true));
    assert!(observed.chunks_exact(4).any(|p| p == [0, 255, 0, 255]));
    assert!(observed.chunks_exact(4).any(|p| p == [255, 0, 255, 255]));

    let first_draw = omitted
        .commands
        .iter()
        .position(|c| matches!(c, Command::Draw(..)))
        .unwrap();
    omitted.commands.remove(first_draw);
    let blank = pixels(&mut vulkan, &omitted, 2);
    assert_eq!(blank, [255, 0, 255, 255].repeat(16));
    let refusal = parity(&expected, &blank, draw.colour).unwrap_err();
    assert!(refusal.starts_with("byte "), "{refusal}");
    let diagnostics = vulkan.close_with_validation_messages().unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    println!("multisampled depth: both executors resolved the draw and refused its omission");
}
