//! Projected ground scorch decals `Producer` (LLP 1208.007 §4).

use crate::blast::{clamp_f32, ScorchMark};
use exact_game_core::{Data, Owner, Tick, ViewId};
use exact_game_math::Vec3;
use exact_game_render_core::{
    Batch, Blend, Changes, Draw, GeometryId, OverlaySlot, Pass, PayloadId, Pipeline, PipelineId,
    Producer, Records, Registrar, Reported, Role, Sampled, VertexFormat, ViewMath,
};

const DECAL_PAYLOAD_BYTES: usize = 48;
const WGSL: &str = crate::text::shader!("decals.wgsl");

/// Tier B look declaring a projected ground scorch decal volume.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.scorch_decal")]
pub struct ScorchDecal {
    pub center: Vec3,
    pub radius: f32,
    pub height: f32,
    pub start_tick: u64,
    pub seed: u32,
    pub tick_hz: f32,
    pub ember_seconds: f32,
    pub char_strength: f32,
    /// Peak linear HDR luminance of cooling ember cracks (`28_000.0` physical cd/m², or `~14.0..24.0` in unit HDR).
    pub ember_luminance: f32,
}

impl ScorchDecal {
    /// Derives a [`ScorchDecal`] look directly from a saved [`ScorchMark`].
    pub fn from_mark(mark: &ScorchMark, tick_hz: f32) -> Self {
        let radius = mark.radius.max(0.4);
        Self {
            center: mark.center,
            radius,
            height: (radius * 0.65).max(0.9),
            start_tick: mark.start_tick,
            seed: mark.seed,
            tick_hz: tick_hz.max(1.0),
            ember_seconds: 3.0,
            char_strength: 0.88,
            ember_luminance: 28_000.0,
        }
    }
}

struct LiveDecal {
    scope: Option<ViewId>,
    owner: Owner,
    payload: PayloadId,
    ember_end_tick: u64,
}

/// Post-opaque `OverlaySlot::Decals` producer projecting unit OBB scorch marks onto
/// opaque ground and masonry geometry using `post.depth` reconstruction.
#[derive(Default)]
pub struct ScorchDecalRenderer {
    pipeline: Option<PipelineId>,
    geometry: Option<GeometryId>,
    live: Vec<LiveDecal>,
    last_tick: Tick,
}

impl ScorchDecalRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    fn encode(d: &ScorchDecal) -> [u8; DECAL_PAYLOAD_BYTES] {
        let mut out = [0u8; DECAL_PAYLOAD_BYTES];
        let floats: [f32; 8] = [
            d.center.x,
            d.center.y,
            d.center.z,
            d.radius.max(0.05),
            d.height.max(0.05),
            d.tick_hz.max(1.0),
            d.ember_seconds.max(0.0),
            clamp_f32(d.char_strength, 0.0, 1.0),
        ];
        for (slot, word) in out[0..32].chunks_exact_mut(4).zip(floats) {
            slot.copy_from_slice(&word.to_le_bytes());
        }
        out[32..36].copy_from_slice(&(d.start_tick as u32).to_le_bytes());
        out[36..40].copy_from_slice(&((d.start_tick >> 32) as u32).to_le_bytes());
        out[40..44].copy_from_slice(&d.seed.to_le_bytes());
        out[44..48].copy_from_slice(&d.ember_luminance.max(0.0).to_le_bytes());
        out
    }
}

/// Unit OBB cube `[-0.5, 0.5]^3` with outward CCW faces (for `Cull::Front` back-face drawing).
fn unit_cube_geometry() -> (Vec<u8>, Vec<u32>) {
    let corners: [[f32; 3]; 8] = [
        [-0.5, -0.5, -0.5],
        [0.5, -0.5, -0.5],
        [0.5, 0.5, -0.5],
        [-0.5, 0.5, -0.5],
        [-0.5, -0.5, 0.5],
        [0.5, -0.5, 0.5],
        [0.5, 0.5, 0.5],
        [-0.5, 0.5, 0.5],
    ];
    let mut vertices = Vec::with_capacity(8 * 12);
    for c in corners {
        for coord in c {
            vertices.extend_from_slice(&coord.to_le_bytes());
        }
    }
    let indices: Vec<u32> = vec![
        // +Z
        4, 5, 6, 4, 6, 7, // -Z
        1, 0, 3, 1, 3, 2, // +X
        5, 1, 2, 5, 2, 6, // -X
        0, 4, 7, 0, 7, 3, // +Y
        3, 7, 6, 3, 6, 2, // -Y
        0, 1, 5, 0, 5, 4,
    ];
    (vertices, indices)
}

impl Producer for ScorchDecalRenderer {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("scorch-decals");
        r.overlay(OverlaySlot::Decals);
        r.passes(&["post.decals"]);
        r.displayed_tick();
        r.deadline();
        r.payload(DECAL_PAYLOAD_BYTES);
        r.look::<ScorchDecal>();
        r.shader_part(1, &[1]);
        r.shader(WGSL);

        let (verts, indices) = unit_cube_geometry();
        self.geometry = Some(r.geometry(&[VertexFormat::Float32x3], verts, Some(indices)));
        self.pipeline = Some(
            r.pipeline(
                Pipeline::new(Role::Color, "decal_vertex", &[VertexFormat::Float32x3])
                    .fragment("decal_fragment")
                    .linear()
                    .single_sample()
                    .color_only()
                    .cull_front()
                    .depth_write(false)
                    .blend(Blend::Alpha)
                    .samples(0, "post.depth", Sampled::Depth),
            ),
        );
    }

    fn until(&self, view: ViewId) -> Option<Tick> {
        let mut max_end = 0u64;
        for decal in &self.live {
            if (decal.scope.is_none() || decal.scope == Some(view))
                && decal.ember_end_tick > max_end
            {
                max_end = decal.ember_end_tick;
            }
        }
        if max_end > self.last_tick.0 {
            Some(Tick(max_end))
        } else {
            None
        }
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        let scope = out.view();
        self.last_tick = changes.tick();

        for (owner, value) in changes.of::<ScorchDecal>() {
            let pos = self
                .live
                .iter()
                .position(|d| d.scope == scope && d.owner == *owner);
            match value {
                Some(decal) => {
                    let bytes = Self::encode(decal);
                    let ember_ticks = exact_game_math::ceil(
                        decal.ember_seconds.max(0.0) * decal.tick_hz.max(1.0),
                    ) as u64;
                    let ember_end_tick = decal.start_tick.saturating_add(ember_ticks);
                    let sort_key = decal.start_tick.min(u64::MAX - 1);
                    if let Some(at) = pos {
                        let entry = &mut self.live[at];
                        entry.ember_end_tick = ember_end_tick;
                        out.update_payload(entry.payload, &bytes);
                        out.set(owner, 0, Draw::new(sort_key).payload(entry.payload));
                    } else {
                        let payload = out.payload(&bytes);
                        self.live.push(LiveDecal {
                            scope,
                            owner: owner.clone(),
                            payload,
                            ember_end_tick,
                        });
                        out.set(owner, 0, Draw::new(sort_key).payload(payload));
                    }
                }
                None => {
                    if let Some(at) = pos {
                        let old = self.live.swap_remove(at);
                        out.remove(owner, 0);
                        out.free_payload(old.payload);
                    }
                }
            }
        }
    }

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if role != Role::Color || pass.name() != "post.decals" {
            return;
        }
        let (Some(pipeline), Some(geometry)) = (self.pipeline, self.geometry) else {
            return;
        };
        pass.draw(Batch::new(pipeline, geometry));
    }

    fn report(&self, _view: &ViewMath, _out: &mut Reported<'_>) {}
}
