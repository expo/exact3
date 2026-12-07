//! Scheduled lit-depth merging, view matrix query, and named pass target view lookup.

use crate::common::{self, ensure, inject, quad, target, Check};
use exact_game_2d::Sprite;
use exact_game_core::*;
use exact_game_render_core::*;
use exact_gpu_device::{Capabilities, Command, Format};

const FLAT: [VertexFormat; 1] = [VertexFormat::Float32x2];
const SHADOW_SIZE: [u32; 2] = [32, 32];
const SCENE_SIZE: [u32; 2] = [64, 64];

const SHADER: &str = r#"
@group(2) @binding(0) var shadow_map: texture_depth_2d;
@vertex fn shadow_v(@location(0) p: vec2f) -> @builtin(position) vec4f { return vec4f(p, 0.5, 1.0); }
@vertex fn color_v(@location(0) p: vec2f) -> @builtin(position) vec4f { return vec4f(p, 0.5, 1.0); }
@fragment fn color_f() -> @location(0) vec4f {
    let d = textureLoad(shadow_map, vec2i(0, 0), 0);
    return vec4f(d, 0.0, 0.0, 1.0);
}
@fragment fn unshadowed_f() -> @location(0) vec4f { return vec4f(0.5, 0.5, 0.0, 1.0); }
@fragment fn plain_f() -> @location(0) vec4f { return vec4f(0.0, 1.0, 0.0, 1.0); }
"#;

const SHADOW_MATRIX: [f32; 16] = [
    2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];
const JITTERED_MATRIX: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.125, -0.25, 0.0, 1.0,
];

#[derive(Default)]
struct ShadowedProducer {
    held: Option<(PipelineId, PipelineId, PipelineId, PipelineId, GeometryId)>,
}

impl Producer for ShadowedProducer {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("shadowed");
        r.look::<Sprite>();
        r.shader(SHADER);
        r.depth_passes(&["shadow"], SHADOW_SIZE);
        r.passes(&["shadow", "linear", "linear2", "view"]);
        let geometry = r.geometry(&FLAT, quad(0.5), None);
        let shadow = r.pipeline(Pipeline::new(Role::DepthOnly, "shadow_v", &FLAT));
        let linear = r.pipeline(
            Pipeline::new(Role::Color, "color_v", &FLAT)
                .fragment("color_f")
                .linear()
                .samples(0, "shadow", Sampled::Depth),
        );
        let linear_unshadowed = r.pipeline(
            Pipeline::new(Role::Color, "color_v", &FLAT)
                .fragment("unshadowed_f")
                .linear(),
        );
        let view = r.pipeline(Pipeline::new(Role::Color, "color_v", &FLAT).fragment("plain_f"));
        self.held = Some((shadow, linear, linear_unshadowed, view, geometry));
    }

    fn fit(&mut self, _: &FrameAt, out: &mut Fitted<'_>) {
        out.camera(0, SHADOW_MATRIX);
    }

    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, _) in c.of::<Sprite>() {
            out.set(owner, 0, Draw::new(0));
        }
    }

    fn draw(&self, _: Role, pass: &mut Pass<'_>) {
        let (shadow, linear, linear_unshadowed, view, geometry) = self.held.unwrap();
        let pipeline = match pass.name() {
            "shadow" => shadow,
            "linear" | "linear2" => {
                if pass.reads("shadow") {
                    linear
                } else {
                    linear_unshadowed
                }
            }
            _ => view,
        };
        pass.draw(Batch::new(pipeline, geometry));
    }

    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

fn setup(fault: Option<RenderFault>) -> (Sim, View, Renderer) {
    let mut sim = common::stage(1);
    let mut view = common::view(64, 64);
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(ShadowedProducer::default());
    inject(&mut renderer, fault);
    common::advance(&mut renderer, &mut sim, &mut [&mut view], 1);
    (sim, view, renderer)
}

fn matrix_from_bytes(bytes: &[u8]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for (dst, chunk) in out.iter_mut().zip(bytes[..64].chunks_exact(4)) {
        *dst = f32::from_le_bytes(chunk.try_into().unwrap());
    }
    out
}

fn check_lit_scheduled(fault: Option<RenderFault>) -> Check {
    let (sim, view, mut renderer) = setup(fault);
    ensure!(
        renderer.pass_target_view(view.id(), "scene").is_none()
            && renderer.pass_target_view(view.id(), "shadow").is_none(),
        "named target view existed before any scheduled frame"
    );

    let passes = [
        ScheduledPass::color()
            .named("linear")
            .target(PassTarget::Linear("scene", SCENE_SIZE))
            .camera(JITTERED_MATRIX),
        ScheduledPass::color()
            .named("view")
            .target(PassTarget::View),
    ];
    let frame = renderer.frame_lit_scheduled(&sim, &view, 1.0, target(0, 1), &passes);

    let mut depth_tex = None;
    let mut depth_view = None;
    let mut linear_tex = None;
    let mut linear_view = None;
    let mut pass_count = 0usize;
    let mut matrices = Vec::new();
    for command in &frame.commands {
        match *command {
            Command::CreateTexture(handle, ref desc) => {
                if desc.format == Format::Depth32Float
                    && desc.size.width == SHADOW_SIZE[0]
                    && desc.size.height == SHADOW_SIZE[1]
                {
                    depth_tex = Some(handle);
                }
                if desc.format == Format::Rgba16Float
                    && desc.size.width == SCENE_SIZE[0]
                    && desc.size.height == SCENE_SIZE[1]
                {
                    linear_tex = Some(handle);
                }
            }
            Command::CreateTextureView(handle, texture) => {
                if Some(texture) == depth_tex {
                    depth_view = Some(handle);
                }
                if Some(texture) == linear_tex {
                    linear_view = Some(handle);
                }
            }
            Command::BeginRenderPass(_) => pass_count += 1,
            Command::WriteBuffer { bytes, .. } if bytes.length >= 64 => {
                let start = bytes.offset as usize;
                let end = start + bytes.length as usize;
                matrices.push(matrix_from_bytes(&frame.bytes[start..end]));
            }
            _ => {}
        }
    }

    ensure!(depth_tex.is_some(), "missing merged depth pass target");
    ensure!(
        pass_count == 3,
        "expected 3 passes (shadow + linear + view), got {pass_count}"
    );
    ensure!(
        matrices.contains(&SHADOW_MATRIX),
        "merged shadow pass did not upload fitted shadow matrix"
    );
    ensure!(
        matrices.contains(&JITTERED_MATRIX),
        "linear pass did not preserve its explicit camera matrix"
    );
    ensure!(
        depth_view.is_some() && renderer.pass_target_view(view.id(), "shadow") == depth_view,
        "pass_target_view did not match created shadow depth view"
    );
    ensure!(
        linear_view.is_some() && renderer.pass_target_view(view.id(), "scene") == linear_view,
        "pass_target_view did not match created linear target view"
    );
    ensure!(
        renderer.pass_target_view(view.id(), "missing").is_none(),
        "unknown named pass target returned Some"
    );

    let mut host = common::Host::new(&[[64, 64]]);
    host.submit(&frame)?;
    Ok(())
}

#[test]
fn frame_lit_scheduled_merges_depth_and_exposes_target_views() {
    check_lit_scheduled(None).unwrap();
}

#[test]
#[cfg(debug_assertions)]
fn seeded_scheduled_skips_depth_merge_is_refused() {
    common::refused(
        check_lit_scheduled(Some(RenderFault::ScheduledSkipsDepthMerge)),
        "missing merged depth pass target",
    );
}

#[test]
fn frame_lit_scheduled_edge_cases_and_target_view_lifecycle() {
    // 1. Schedule with no linear pass runs unmodified (no depth pass merged).
    let (sim, view, mut renderer) = setup(None);
    let plain = [ScheduledPass::color()
        .named("view")
        .target(PassTarget::View)];
    let frame = renderer.frame_lit_scheduled(&sim, &view, 1.0, target(0, 1), &plain);
    let passes = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::BeginRenderPass(_)))
        .count();
    assert_eq!(passes, 1);
    assert!(renderer.pass_target_view(view.id(), "shadow").is_none());

    // 2. Schedule with two linear passes merges depth ahead of only the first.
    let two_linear = [
        ScheduledPass::color()
            .named("linear")
            .target(PassTarget::Linear("scene_a", SCENE_SIZE))
            .camera(JITTERED_MATRIX),
        ScheduledPass::color()
            .named("linear2")
            .target(PassTarget::Linear("scene_b", SCENE_SIZE)),
        ScheduledPass::color()
            .named("view")
            .target(PassTarget::View),
    ];
    let frame = renderer.frame_lit_scheduled(&sim, &view, 1.0, target(0, 1), &two_linear);
    let passes = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::BeginRenderPass(_)))
        .count();
    assert_eq!(
        passes, 4,
        "depth pass merges only once before first linear pass"
    );
    let first_view = renderer
        .pass_target_view(view.id(), "scene_a")
        .expect("scene_a target view");
    assert!(renderer.pass_target_view(view.id(), "scene_b").is_some());

    // 3. Device rebuild clears prior generation target views and yields fresh handles.
    renderer.rebuild(2);
    assert!(
        renderer.pass_target_view(view.id(), "scene_a").is_none(),
        "rebuild did not clear prior named target view"
    );
    let _ = renderer.frame_lit_scheduled(&sim, &view, 1.0, target(0, 2), &two_linear);
    let rebuilt_view = renderer
        .pass_target_view(view.id(), "scene_a")
        .expect("rebuilt scene_a target view");
    assert_eq!(rebuilt_view.generation, 2);
    assert_ne!(rebuilt_view, first_view);

    // 4. Retiring the view target releases its named target views.
    let _ = renderer.retire_view_target(target(0, 2), view.id());
    renderer.forget(view.id());
    assert!(
        renderer.pass_target_view(view.id(), "scene_a").is_none(),
        "retire_view_target did not release named target view"
    );

    // 5. Refusal order: View::lit() without lit Post refuses with E0216 even on unsynced view.
    let lit_view = common::view(64, 64).lit();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        renderer.frame_lit_scheduled(&sim, &lit_view, 1.0, target(0, 2), &plain)
    }))
    .expect_err("lit view without lit post must panic");
    let is_lit_missing = panic
        .downcast_ref::<exact_game_core::data::refusal::Refusal>()
        .is_some_and(|r| r.code == "E0216")
        || panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .is_some_and(|s| s.contains("capable post producer") || s.contains("E0216"));
    assert!(
        is_lit_missing,
        "expected lit_missing refusal before seat(), got: {panic:?}"
    );
}

#[test]
fn view_matrix_matches_view_pass_globals_across_phases() {
    let mut sim = common::stage(1);
    let mut view = common::view(80, 40).with_anchor(
        "dolly",
        Rect {
            x: 2.0,
            y: 5.0,
            width: 0.0,
            height: 0.0,
        },
    );

    let mut renderer = common::renderer(None);
    common::advance(&mut renderer, &mut sim, &mut [&mut view], 2);

    let m0 = renderer.view_matrix(&sim, &view, 0.0);
    let m1 = renderer.view_matrix(&sim, &view, 1.0);
    assert_ne!(
        m0, m1,
        "moving dolly camera should interpolate across phases"
    );

    for phase in [0.0f32, 0.5, 1.0] {
        let expected = renderer.view_matrix(&sim, &view, phase);
        let frame = renderer.frame(&sim, &view, phase, target(0, 1));
        let found = frame.commands.iter().any(|c| match *c {
            Command::WriteBuffer { bytes, .. } if bytes.length >= 64 => {
                let start = bytes.offset as usize;
                let end = start + bytes.length as usize;
                matrix_from_bytes(&frame.bytes[start..end]) == expected
            }
            _ => false,
        });
        assert!(
            found,
            "view_matrix at phase {phase} did not match globals matrix written by Renderer::frame"
        );
    }

    for bad_phase in [-0.1f32, 1.5, f32::NAN] {
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                renderer.view_matrix(&sim, &view, bad_phase)
            }))
            .is_err(),
            "view_matrix accepted invalid phase {bad_phase}"
        );
    }

    // Unsynced view refusal.
    let unsynced = common::view_of(9, 80, 40);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            renderer.view_matrix(&sim, &unsynced, 1.0)
        }))
        .is_err(),
        "view_matrix accepted unsynced view"
    );

    // Unsynced sim refusal after advancing simulation without renderer.sync.
    sim.step(1);
    sim.present(&Settings::default());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            renderer.view_matrix(&sim, &view, 1.0)
        }))
        .is_err(),
        "view_matrix accepted unsynced sim"
    );
}
