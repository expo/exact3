#![cfg(not(target_arch = "wasm32"))]
use crate::lit_scene;
use exact_game_core::Settings;
use exact_game_mesh::Mesh;
use exact_game_render_core::*;
use exact_gpu_device::{
    Capabilities, Command, Cull, Device, Frame, ReplyBody, SampleCount, SubmissionId,
};
use exact_gpu_wgpu::WgpuDevice;

#[derive(Default)]
struct Triangles(Option<([PipelineId; 3], GeometryId)>);

impl Producer for Triangles {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("culled-triangles");
        r.look::<Mesh>();
        // Each row has a counter-clockwise triangle on the left and its reflection on the right.
        r.shader(
            r#"
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array(vec2f(-0.9, -0.25), vec2f(-0.1, -0.25), vec2f(-0.5, 0.25));
    let side = select(1., -1., i % 6u >= 3u);
    let y = (1. - f32(i / 6u)) * 0.625;
    return vec4f(p[i % 3u] * vec2f(side, 1.) + vec2f(0., y), 0.5, 1.);
}
@fragment fn fragment() -> @location(0) vec4f { return vec4f(1,0,0,1); }
"#,
        );
        let layout = &[VertexFormat::Float32];
        let both = Pipeline::new(Role::Color, "vertex", layout).fragment("fragment");
        let back = both.clone().cull_back();
        let front = both.clone().cull_front();
        assert_ne!(front, both);
        assert_ne!(front, back);
        assert_eq!(back.clone().cull_front(), front);
        assert_eq!(front.clone().cull_back(), back);
        let pipelines = [back, front, both].map(|p| r.pipeline(p));
        let geometry = r.geometry(layout, vec![0; 18 * 4], Some((0..18).collect()));
        self.0 = Some((pipelines, geometry));
    }

    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, _) in c.of::<Mesh>() {
            out.set(owner, 0, Draw::new(0));
        }
    }

    fn draw(&self, _: Role, p: &mut Pass<'_>) {
        let (pipelines, geometry) = self.0.unwrap();
        for (row, pipeline) in pipelines.into_iter().enumerate() {
            p.draw(Batch::new(pipeline, geometry).range(row as u32 * 6, 6));
        }
    }

    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

fn frame(samples: SampleCount) -> Frame {
    let (mut sim, mut view, _) = lit_scene::prepare::<false>(false);
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.msaa(samples);
    renderer.add(Triangles::default());
    renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    lit_scene::draw(&sim, &view, &mut renderer, true)
}

fn pixels(frame: &Frame) -> Vec<u8> {
    let mut gpu = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    gpu.submit(SubmissionId(1), frame);
    let watchdog = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        for reply in gpu.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => return bytes,
                ReplyBody::Refused(r) => panic!("{r:?}"),
                ReplyBody::Fault { reason, .. } => panic!("{reason}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < watchdog, "GPU watchdog");
    }
}

fn centres(bytes: &[u8]) -> [[u8; 4]; 6] {
    [(8, 6), (24, 6), (8, 16), (24, 16), (8, 26), (24, 26)].map(|(x, y)| {
        let at = (32 * y + x) * 4;
        bytes[at..at + 4].try_into().unwrap()
    })
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const EXPECTED: [[u8; 4]; 6] = [RED, BLACK, BLACK, RED, RED, RED];

#[test]
fn face_culling_selects_opposite_windings_on_one_geometry() {
    for samples in [SampleCount::One, SampleCount::Four] {
        let frame = frame(samples);
        let modes: Vec<_> = frame
            .commands
            .iter()
            .filter_map(|command| match command {
                Command::CreateRenderPipeline(_, desc) => Some((desc.cull, desc.samples)),
                _ => None,
            })
            .collect();
        assert_eq!(
            modes,
            [Cull::Back, Cull::Front, Cull::None].map(|mode| (mode, samples))
        );
        assert_eq!(centres(&pixels(&frame)), EXPECTED);
    }
}

#[test]
#[cfg(debug_assertions)]
fn seeded_dropped_culling_is_refused_by_the_same_pixels() {
    for dropped in [Cull::Back, Cull::Front] {
        let mut frame = frame(SampleCount::One);
        for command in &mut frame.commands {
            let Command::CreateRenderPipeline(_, desc) = command else {
                continue;
            };
            if desc.cull == dropped {
                desc.cull = Cull::None;
            }
        }
        assert_ne!(centres(&pixels(&frame)), EXPECTED, "{dropped:?}");
    }
}
