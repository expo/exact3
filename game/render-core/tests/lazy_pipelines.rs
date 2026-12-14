//! A batch on a lazy pipeline finds what waits for it by producer and pipeline:
//! one lookup, however many other lazy pipelines no frame has drawn.
#![cfg(debug_assertions)]
use crate::common;
use common::*;
use exact_game_render_core::*;
use exact_gpu_device::{Capabilities, Command};

const FLAT: [VertexFormat; 1] = [VertexFormat::Float32x2];
const SHADER: &str = r#"
@vertex fn vertex(@location(0) p: vec2f) -> @builtin(position) vec4f { return vec4f(p, 0.5, 1.0); }
@vertex fn preferred(@location(0) p: vec2f) -> @builtin(position) vec4f { return vec4f(p, 0.5, 1.0); }
@fragment fn fragment() -> @location(0) vec4f { return vec4f(1.0, 0.0, 1.0, 1.0); }
"#;

/// Draws each ring on one lazy pipeline, registered between `unused` lazy
/// pipelines that no batch draws.
struct Waiting {
    unused: u32,
    held: Option<(PipelineId, GeometryId)>,
}

impl Producer for Waiting {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("waiting");
        r.look::<Ring>();
        r.shader(SHADER);
        let geometry = r.geometry(&FLAT, quad(0.25), None);
        let lazy = || {
            Pipeline::new(Role::Color, "vertex", &FLAT)
                .fragment("fragment")
                .lazy()
        };
        for _ in 0..self.unused / 2 {
            r.pipeline(lazy());
        }
        let drawn = r.pipeline(lazy());
        for _ in self.unused / 2..self.unused {
            let mut preferred = lazy();
            preferred.vertex = "preferred".into();
            r.pipeline(preferred);
        }
        self.held = Some((drawn, geometry));
    }

    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, ring) in c.of::<Ring>() {
            if ring.is_none() {
                out.remove(owner, 0);
            } else {
                out.set(owner, 0, Draw::new(0));
            }
        }
    }

    fn draw(&self, _: Role, pass: &mut Pass<'_>) {
        let (pipeline, geometry) = self.held.expect("a registered producer");
        pass.draw(Batch::new(pipeline, geometry));
    }

    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

#[test]
fn hints_are_ordered_and_leave_unused_handles_pending() {
    let mut sim = stage(1);
    direct(&mut sim, 0, |actor| actor.lit = 1);
    let mut r = Renderer::new(Capabilities::default(), 1, 1);
    r.add(Waiting {
        unused: 2,
        held: None,
    });
    let hints = |r: &Renderer| r.pipeline_hints("waiting", "preferred");
    assert!(hints(&r).commands.is_empty());
    let mut v = view(64, 64);
    advance(&mut r, &mut sim, &mut [&mut v], 0);
    let frame = r.frame(&sim, &v, 1.0, target(0, 1));
    assert!(r.pipeline_hints("other", "").commands.is_empty());
    let pending = hints(&r);
    assert_eq!(
        exact_gpu_device::encode(&pending),
        exact_gpu_device::encode(&hints(&r))
    );
    let entries: Vec<_> = pending
        .commands
        .iter()
        .map(|c| {
            let Command::CreateRenderPipeline(handle, desc) = c else {
                panic!()
            };
            assert!(!frame
                .commands
                .iter()
                .any(|cmd| { matches!(cmd, Command::CreateRenderPipeline(h, _) if h == handle) }));
            let entry = desc.vertex_entry;
            let start = entry.offset as usize;
            &pending.bytes[start..start + entry.length as usize]
        })
        .collect();
    assert_eq!(entries, [b"preferred".as_slice(), b"vertex".as_slice()]);
}

/// Over `frames` frames after the first, each drawing one batch on the lazy
/// pipeline: the pending pipelines examined, and the pipelines every frame
/// created.
fn lazy_lookups(unused: u32, frames: u64, fault: Option<RenderFault>) -> (u64, usize) {
    let mut sim = stage(1);
    direct(&mut sim, 0, |actor| actor.lit = 1);
    let mut r = Renderer::new(Capabilities::default(), 1, 1);
    r.add(Waiting { unused, held: None });
    inject(&mut r, fault);
    let mut v = view(64, 64);
    advance(&mut r, &mut sim, &mut [&mut v], 0);
    let created = |frame: &exact_gpu_device::Frame| {
        let made = frame.commands.iter();
        made.filter(|command| matches!(command, Command::CreateRenderPipeline(..)))
            .count()
    };
    let mut made = created(&r.frame(&sim, &v, 1.0, target(0, 1)));
    let before = r.lazy_pipeline_visits();
    for _ in 0..frames {
        let frame = r.frame(&sim, &v, 1.0, target(0, 1));
        assert!(frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::Draw(..))));
        made += created(&frame);
    }
    (r.lazy_pipeline_visits() - before, made)
}

/// The bound: one pending pipeline examined for each batch drawn while another
/// lazy pipeline waits, and none once none waits.
fn bounded(unused: u32, frames: u64, fault: Option<RenderFault>) -> Result<(), String> {
    let (visits, made) = lazy_lookups(unused, frames, fault);
    eprintln!("{unused} unused lazy pipelines: {visits} examined in {frames} frames, {made} made");
    let bound = if unused == 0 { 0 } else { frames };
    if made != 1 {
        return Err(format!(
            "{made} pipelines made, where only the drawn one is"
        ));
    }
    (visits <= bound).then_some(()).ok_or_else(|| {
        format!("{unused} unused lazy pipelines: {visits} examined in {frames} frames over {bound}")
    })
}

#[test]
fn a_drawn_lazy_pipeline_is_found_in_one_lookup_beside_unused_ones() {
    for unused in [0, 8, 64] {
        bounded(unused, 8, None).unwrap();
    }
}

#[test]
fn seeded_a_scan_of_waiting_lazy_pipelines_is_refused() {
    for unused in [8, 64] {
        let refused = bounded(unused, 8, Some(RenderFault::LazyPipelineScan)).unwrap_err();
        assert!(refused.contains("examined"), "{refused}");
    }
}
