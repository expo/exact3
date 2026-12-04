//! Stylized physical water renderer (`WaterRenderer` `Producer`).

use crate::wave::{clamp_f32, normalized_steepnesses, unit_dir2, unit_dir3, WaterSurface};
use exact_game_core::{Owner, Tick, ViewId};
use exact_game_math::sqrt;
use exact_game_render_core::{
    Batch, Blend, Changes, Draw, GeometryId, OverlaySlot, Pass, PassTarget, PayloadId, Pipeline,
    PipelineId, Producer, Records, Registrar, Reported, Role, Sampled, VertexFormat, ViewMath,
};

const PAYLOAD_BYTES: usize = 224;
const GRID_DIVS: usize = 128;
const GRID_VERTS: usize = GRID_DIVS + 1;
const HARBOR_RADIUS: f32 = 24.0;
const HORIZON_RADIUS: f32 = 300.0;
const HARBOR_SPLIT: f32 = 0.65;

const WGSL: &str = crate::text::shader!("water.wgsl");

struct LiveSurface {
    scope: Option<ViewId>,
    owner: Owner,
    payload: PayloadId,
}

/// Renders [`WaterSurface`] looks into `"post.water"` (`OverlaySlot::Water`) over `"post.scene"`
/// and writes water depth to `"post.depth"`.
#[derive(Default)]
pub struct WaterRenderer {
    pipeline: Option<PipelineId>,
    grid: Option<GeometryId>,
    live: Vec<LiveSurface>,
}

impl WaterRenderer {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Producer for WaterRenderer {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("water");
        r.overlay(OverlaySlot::Water);
        r.passes(&["post.water"]);
        r.look::<WaterSurface>();
        r.displayed_tick();
        r.deadline();
        r.shader_part(1, &[1]);
        r.payload(PAYLOAD_BYTES);
        r.shader(WGSL);

        let (vertices, indices) = build_radial_grid();
        self.grid = Some(r.geometry(&[VertexFormat::Float32x3], vertices, Some(indices)));
        self.pipeline = Some(
            r.pipeline(
                Pipeline::new(Role::Color, "water_vertex", &[VertexFormat::Float32x3])
                    .fragment("water_fragment")
                    .linear()
                    .single_sample()
                    .depth_write(true)
                    .blend(Blend::Opaque)
                    .samples(0, "post.opaque_color", Sampled::Color)
                    .samples(1, "post.opaque_depth", Sampled::Depth),
            ),
        );
    }

    fn until(&self, view: ViewId) -> Option<Tick> {
        let active = self
            .live
            .iter()
            .any(|s| s.scope.is_none() || s.scope == Some(view));
        active.then_some(Tick(u64::MAX))
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        let scope = out.view();
        for (owner, value) in changes.of::<WaterSurface>() {
            let existing = self
                .live
                .iter()
                .position(|s| s.scope == scope && &s.owner == owner);
            let Some(surface) = value else {
                if let Some(at) = existing {
                    let removed = self.live.swap_remove(at);
                    out.remove(owner, 0);
                    out.free_payload(removed.payload);
                }
                continue;
            };
            let bytes = encode(surface);
            if let Some(at) = existing {
                let payload = self.live[at].payload;
                out.update_payload(payload, &bytes);
                out.set(owner, 0, Draw::new(0).payload(payload));
            } else {
                let payload = out.payload(&bytes);
                self.live.push(LiveSurface {
                    scope,
                    owner: owner.clone(),
                    payload,
                });
                out.set(owner, 0, Draw::new(0).payload(payload));
            }
        }
    }

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if role != Role::Color
            || pass.name() != "post.water"
            || !matches!(pass.target(), PassTarget::Linear(..))
        {
            return;
        }
        let (Some(pipeline), Some(grid)) = (self.pipeline, self.grid) else {
            return;
        };
        if pass.records() > 0 {
            pass.draw(Batch::new(pipeline, grid));
        }
    }

    fn report(&self, _view: &ViewMath, _out: &mut Reported<'_>) {}
}

/// Maps normalized square `u, v in [-1, 1]` smoothly onto a disk of `HORIZON_RADIUS`
/// with dense `~0.18 m` spacing at the center, high fidelity across `[-24, 24] m`,
/// and C1 quadratic stretching out to `300 m`.
pub fn map_radial_point(u: f32, v: f32) -> [f32; 2] {
    let dx = u * sqrt((1.0 - 0.5 * v * v).max(0.0));
    let dz = v * sqrt((1.0 - 0.5 * u * u).max(0.0));
    let s = sqrt(dx * dx + dz * dz);
    if s <= 1e-7 {
        return [0.0, 0.0];
    }
    let a0 = 11.5_f32;
    let s0 = HARBOR_SPLIT;
    let b0 = (HARBOR_RADIUS - a0 * s0) / (s0 * s0);
    let r = if s <= s0 {
        a0 * s + b0 * s * s
    } else {
        let slope0 = a0 + 2.0 * b0 * s0;
        let rem = 1.0 - s0;
        let a2 = (HORIZON_RADIUS - HARBOR_RADIUS - slope0 * rem) / (rem * rem);
        let d = s - s0;
        HARBOR_RADIUS + slope0 * d + a2 * d * d
    };
    let scale = r / s;
    [dx * scale, dz * scale]
}

/// Each vertex is its rest position and the widest gap to its grid neighbours: the
/// shader leaves out of the mesh any wave too short for that spacing to carry, so a
/// coarse ring never point-samples a wave at a random phase (the per-pixel normals
/// still draw it).
fn build_radial_grid() -> (Vec<u8>, Vec<u32>) {
    let half = (GRID_DIVS / 2) as f32;
    let at = |i: usize, j: usize| map_radial_point(i as f32 / half - 1.0, j as f32 / half - 1.0);
    let mut vertices = Vec::with_capacity(GRID_VERTS * GRID_VERTS * 12);
    for j in 0..GRID_VERTS {
        for i in 0..GRID_VERTS {
            let [x, z] = at(i, j);
            let mut spacing = 0.0f32;
            for (di, dj) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                let (ni, nj) = (i as i32 + di, j as i32 + dj);
                if ni < 0 || nj < 0 || ni >= GRID_VERTS as i32 || nj >= GRID_VERTS as i32 {
                    continue;
                }
                let [nx, nz] = at(ni as usize, nj as usize);
                spacing = spacing.max(sqrt((nx - x) * (nx - x) + (nz - z) * (nz - z)));
            }
            vertices.extend_from_slice(&x.to_le_bytes());
            vertices.extend_from_slice(&z.to_le_bytes());
            vertices.extend_from_slice(&spacing.to_le_bytes());
        }
    }
    let mut indices = Vec::with_capacity(GRID_DIVS * GRID_DIVS * 6);
    let stride = GRID_VERTS as u32;
    for j in 0..GRID_DIVS as u32 {
        for i in 0..GRID_DIVS as u32 {
            let i00 = j * stride + i;
            let i10 = i00 + 1;
            let i01 = i00 + stride;
            let i11 = i01 + 1;
            // Counter-clockwise upward (+Y) facing triangles.
            indices.extend_from_slice(&[i00, i01, i10, i10, i01, i11]);
        }
    }
    (vertices, indices)
}

fn finite_or(x: f32, fallback: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        fallback
    }
}

fn encode(surface: &WaterSurface) -> [u8; PAYLOAD_BYTES] {
    let steep = normalized_steepnesses(surface);
    let sun = unit_dir3(surface.sun_dir);
    let mut slots = [0.0f32; PAYLOAD_BYTES / 4];

    slots[0..4].copy_from_slice(&[
        finite_or(surface.base_height, 0.0),
        clamp_f32(finite_or(surface.sea_state, 1.0), 0.0, 2.5),
        finite_or(surface.tick_hz, 60.0).max(1.0),
        finite_or(surface.absorption_depth, 4.0).max(0.05),
    ]);
    slots[4..8].copy_from_slice(&[
        finite_or(surface.shallow_colour[0], 0.0).max(0.0),
        finite_or(surface.shallow_colour[1], 0.0).max(0.0),
        finite_or(surface.shallow_colour[2], 0.0).max(0.0),
        finite_or(surface.foam_depth, 0.5).max(0.0),
    ]);
    slots[8..12].copy_from_slice(&[
        finite_or(surface.deep_colour[0], 0.0).max(0.0),
        finite_or(surface.deep_colour[1], 0.0).max(0.0),
        finite_or(surface.deep_colour[2], 0.0).max(0.0),
        finite_or(surface.caustics_strength, 0.0).max(0.0),
    ]);
    slots[12..16].copy_from_slice(&[
        finite_or(surface.foam_colour[0], 1.0).max(0.0),
        finite_or(surface.foam_colour[1], 1.0).max(0.0),
        finite_or(surface.foam_colour[2], 1.0).max(0.0),
        0.0,
    ]);
    slots[16..20].copy_from_slice(&[sun[0], sun[1], sun[2], 0.0]);
    slots[20..24].copy_from_slice(&[
        finite_or(surface.sun_colour[0], 0.0).max(0.0),
        finite_or(surface.sun_colour[1], 0.0).max(0.0),
        finite_or(surface.sun_colour[2], 0.0).max(0.0),
        0.0,
    ]);
    slots[24..28].copy_from_slice(&[
        finite_or(surface.sky_zenith[0], 0.0).max(0.0),
        finite_or(surface.sky_zenith[1], 0.0).max(0.0),
        finite_or(surface.sky_zenith[2], 0.0).max(0.0),
        0.0,
    ]);
    slots[28..32].copy_from_slice(&[
        finite_or(surface.sky_horizon[0], 0.0).max(0.0),
        finite_or(surface.sky_horizon[1], 0.0).max(0.0),
        finite_or(surface.sky_horizon[2], 0.0).max(0.0),
        0.0,
    ]);

    for (i, w) in surface.waves.iter().enumerate() {
        let dir = unit_dir2(w.dir);
        let base = 32 + i * 4;
        slots[base..base + 4].copy_from_slice(&[
            dir[0],
            dir[1],
            finite_or(w.amplitude, 0.0).max(0.0),
            finite_or(w.wavelength, 1.0).max(0.05),
        ]);
        slots[48 + i] = steep[i];
        slots[52 + i] = finite_or(w.speed, 0.0);
    }

    let mut out = [0u8; PAYLOAD_BYTES];
    for (i, v) in slots.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}
