//! 6-way directional lit fireball and billowing smoke `Producer` (LLP 1208.007 §2).

use crate::blast::{clamp_f32, hash_combine, hash_unit, ActiveBlast};
use exact_game_core::data::shared_sort_by_key;
use exact_game_core::{Data, Owner, Tick, ViewId};
use exact_game_math::{cos, exp, sin, Vec3};
use exact_game_render_core::{
    Batch, Blend, Changes, Draw, FrameAt, FrameData, GeometryId, OverlaySlot, Pass, PayloadId,
    Pipeline, PipelineId, Producer, Records, Registrar, Reported, Role, Sampled, VertexFormat,
    ViewMath,
};
use exact_gpu_device::Stages;

/// Maximum simultaneous billboard puffs expanded per frame into `frame_buffer(1)`.
pub const MAX_PUFFS: usize = 160;
const PUFF_BYTES: usize = 64;
const LIGHTING_PAYLOAD_BYTES: usize = 64;
const WGSL: &str = crate::text::shader!("plumes.wgsl");

/// Tier B look emitted from a saved [`ActiveBlast`] to render 6-way lit fireball,
/// mushroom smoke column, ground dust shock ring, and incandescent spark streaks.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.blast_plume")]
pub struct BlastPlume {
    pub origin: Vec3,
    pub radius: f32,
    pub start_tick: u64,
    pub duration_ticks: u32,
    pub seed: u32,
    pub tick_hz: f32,
    pub intensity: f32,
}

impl BlastPlume {
    /// Derives a [`BlastPlume`] look directly from a saved [`ActiveBlast`].
    pub fn from_blast(blast: &ActiveBlast, tick_hz: f32) -> Self {
        Self {
            origin: blast.origin,
            radius: blast.radius.max(0.25),
            start_tick: blast.start_tick,
            duration_ticks: blast.duration_ticks.max(1),
            seed: blast.seed,
            tick_hz: tick_hz.max(1.0),
            intensity: clamp_f32(blast.power / 100.0, 0.5, 2.0),
        }
    }
}

/// Distinct lighting look for [`BlastPlumeRenderer`] (avoids `E0253` duplicate-look conflict
/// with `exact_game_3d::Sun` / `Environment`).
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.plume_lighting")]
pub struct PlumeLighting {
    /// Direction sunlight travels (e.g. `Vec3::new(-0.4, -0.8, -0.4)`).
    pub sun_direction: Vec3,
    /// Linear sun tint colour.
    pub sun_colour: [f32; 3],
    /// Sun illuminance in lux (e.g. `60_000.0`).
    pub sun_intensity: f32,
    /// Sky hemisphere ambient luminance in `cd/m^2`.
    pub sky_colour: [f32; 3],
    /// Ground bounce hemisphere luminance in `cd/m^2`.
    pub ground_colour: [f32; 3],
    /// Peak blackbody fireball core luminance in `cd/m^2` (default `45_000.0`).
    pub fireball_luminance: f32,
}

impl Default for PlumeLighting {
    fn default() -> Self {
        Self {
            sun_direction: Vec3::new(-0.45, -0.78, -0.42),
            sun_colour: [1.0, 0.92, 0.78],
            sun_intensity: 60_000.0,
            sky_colour: [4_500.0, 6_000.0, 8_500.0],
            ground_colour: [2_200.0, 1_800.0, 1_400.0],
            fireball_luminance: 45_000.0,
        }
    }
}

struct PuffEntry {
    sort_key: u64,
    data: [f32; 16],
}

/// Post-opaque `OverlaySlot::Plumes` producer rendering 6-way lit explosion fireballs,
/// billowing smoke columns, dust rings, and hot sparks.
#[derive(Default)]
pub struct BlastPlumeRenderer {
    pipeline: Option<PipelineId>,
    geometry: Option<GeometryId>,
    lighting: PlumeLighting,
    lighting_rows: Vec<(Option<ViewId>, Owner, PlumeLighting)>,
    lighting_payload: Option<PayloadId>,
    plumes: Vec<(Option<ViewId>, Owner, BlastPlume)>,
    drawers: Vec<(Option<ViewId>, Owner)>,
    last_tick: Tick,
    view_nonempty: Vec<(ViewId, bool)>,
    scratch: Vec<u8>,
}

impl BlastPlumeRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    fn has_live_plume_for(&self, view: ViewId) -> bool {
        let now = self.last_tick.0;
        self.plumes.iter().any(|(scope, _, p)| {
            (scope.is_none() || *scope == Some(view))
                && now < p.start_tick.saturating_add(u64::from(p.duration_ticks))
        })
    }

    fn effective_lighting(&self) -> PlumeLighting {
        self.lighting_rows
            .last()
            .map_or(PlumeLighting::default(), |(_, _, l)| *l)
    }

    fn encode_lighting(l: &PlumeLighting) -> [u8; LIGHTING_PAYLOAD_BYTES] {
        let dir = l.sun_direction.normalize_or_zero();
        let dir = if dir.length_squared() < 1e-6 {
            Vec3::new(0.0, -1.0, 0.0)
        } else {
            dir
        };
        let words: [f32; 16] = [
            dir.x,
            dir.y,
            dir.z,
            l.sun_intensity.max(0.0),
            l.sun_colour[0].max(0.0),
            l.sun_colour[1].max(0.0),
            l.sun_colour[2].max(0.0),
            l.fireball_luminance.max(0.0),
            l.sky_colour[0].max(0.0),
            l.sky_colour[1].max(0.0),
            l.sky_colour[2].max(0.0),
            0.0,
            l.ground_colour[0].max(0.0),
            l.ground_colour[1].max(0.0),
            l.ground_colour[2].max(0.0),
            0.0,
        ];
        let mut out = [0u8; LIGHTING_PAYLOAD_BYTES];
        for (slot, word) in out.chunks_exact_mut(4).zip(words) {
            slot.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

fn puff_quad_geometry() -> (Vec<u8>, Vec<u32>) {
    let corners: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let mut vertices = Vec::with_capacity(MAX_PUFFS * 4 * 8);
    let mut indices = Vec::with_capacity(MAX_PUFFS * 6);
    for q in 0..MAX_PUFFS {
        for c in corners {
            vertices.extend_from_slice(&c[0].to_le_bytes());
            vertices.extend_from_slice(&c[1].to_le_bytes());
        }
        let b = (q * 4) as u32;
        indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    (vertices, indices)
}

#[inline]
fn descending_f32_key(value: f32) -> u64 {
    let bits = if value.is_finite() {
        value.to_bits()
    } else {
        f32::MIN.to_bits()
    };
    let ordered = bits ^ if bits >> 31 == 0 { 1 << 31 } else { u32::MAX };
    u64::from(!ordered)
}

struct ExpandCtx {
    cam_pos: Vec3,
    cam_fwd: Vec3,
    fireball_lum: f32,
}

fn expand_plume(
    plume: &BlastPlume,
    age_s: f32,
    u: f32,
    budget: usize,
    ctx: &ExpandCtx,
    out: &mut Vec<PuffEntry>,
) {
    let radius = plume.radius.max(0.25);
    let fire_origin = plume.origin + Vec3::new(0.0, radius * 0.22 * (1.0 - exp(-age_s * 3.2)), 0.0);
    let fire_decay = exp(-age_s * 3.8);
    let fire_energy = ctx.fireball_lum * plume.intensity * fire_decay;

    let n_core = (budget * 26 / 100).max(1);
    let n_smoke = (budget * 40 / 100).max(1);
    let n_ring = (budget * 19 / 100).max(1);
    let n_sparks = budget.saturating_sub(n_core + n_smoke + n_ring);

    let push_puff = |out: &mut Vec<PuffEntry>,
                     pos: Vec3,
                     puff_r: f32,
                     temp: f32,
                     opacity: f32,
                     rot: f32,
                     seed_f: f32,
                     kind: u32,
                     density: f32| {
        if puff_r <= 0.001 || opacity <= 0.002 {
            return;
        }
        // Match the billboard's camera-forward bias (`-cam_fwd * puff_r * 0.42`) in plumes.wgsl
        // so back-to-front sorting agrees with hardware depth writes and sparks aren't Z-culled.
        let depth = (pos - ctx.cam_pos).dot(ctx.cam_fwd) - puff_r * 0.42;
        out.push(PuffEntry {
            sort_key: descending_f32_key(depth),
            data: [
                pos.x,
                pos.y,
                pos.z,
                puff_r,
                fire_origin.x,
                fire_origin.y,
                fire_origin.z,
                fire_energy,
                u,
                temp,
                opacity,
                rot,
                seed_f,
                kind as f32,
                density,
                plume.intensity,
            ],
        });
    };

    // 1. Incandescent fireball core puffs (rapid exponential ease-out).
    let core_expand = 1.0 - exp(-age_s * 7.5);
    let core_fade = clamp_f32(1.0 - u * 1.85, 0.0, 1.0);
    if core_fade > 0.005 {
        for i in 0..n_core {
            let idx = i as u32;
            let h = hash_combine(plume.seed, idx.wrapping_add(101));
            let theta = hash_unit(h, idx, 1) * core::f32::consts::TAU;
            let elev = hash_unit(h, idx, 2) * 0.9 - 0.15;
            let radial = if i == 0 {
                0.0
            } else {
                (0.18 + 0.38 * hash_unit(h, idx, 3)) * radius * core_expand
            };
            let pos = plume.origin
                + Vec3::new(
                    cos(theta) * radial,
                    (0.14 + elev * 0.45 * core_expand) * radius + age_s * radius * 0.35,
                    sin(theta) * radial,
                );
            let puff_r =
                radius * (0.28 + 0.36 * core_expand) * (0.75 + 0.45 * hash_unit(h, idx, 4));
            let temp = clamp_f32(
                (1.15 - u * 1.45) * (0.85 + 0.3 * hash_unit(h, idx, 5)),
                0.0,
                1.3,
            );
            let opacity = core_fade * (0.82 + 0.16 * hash_unit(h, idx, 6));
            let rot = hash_unit(h, idx, 7) * core::f32::consts::TAU + age_s * 0.6;
            push_puff(
                out,
                pos,
                puff_r,
                temp,
                opacity,
                rot,
                hash_unit(h, idx, 8),
                0,
                1.1,
            );
        }
    }

    // 2. Rising turbulent mushroom smoke column.
    let smoke_expand = 1.0 - exp(-age_s * 2.1);
    let smoke_in = clamp_f32((u - 0.02) / 0.14, 0.0, 1.0);
    let smoke_out = clamp_f32((1.0 - u) / 0.55, 0.0, 1.0);
    let smoke_alpha = smoke_in * smoke_out;
    if smoke_alpha > 0.005 {
        for i in 0..n_smoke {
            let idx = i as u32;
            let h = hash_combine(plume.seed, idx.wrapping_add(307));
            let theta = hash_unit(h, idx, 1) * core::f32::consts::TAU;
            let layer = (i as f32 + 0.5) / (n_smoke as f32);
            let is_cap = layer > 0.38;
            let rise = if is_cap {
                radius * (0.35 + 1.35 * smoke_expand * (0.75 + 0.45 * layer))
            } else {
                radius * (0.15 + 0.85 * smoke_expand * layer)
            };
            let spread = if is_cap {
                radius * (0.22 + 0.68 * smoke_expand * (0.5 + 0.5 * hash_unit(h, idx, 2)))
            } else {
                radius * (0.10 + 0.26 * smoke_expand * hash_unit(h, idx, 2))
            };
            let pos = plume.origin + Vec3::new(cos(theta) * spread, rise, sin(theta) * spread);
            let puff_r =
                radius * (0.24 + 0.52 * smoke_expand) * (0.7 + 0.55 * hash_unit(h, idx, 3));
            // Lower core-adjacent smoke glows briefly orange from inside before cooling to dark soot.
            let temp = clamp_f32((0.68 - u * 1.6) * (1.0 - layer * 0.55), 0.0, 0.85);
            let rot = hash_unit(h, idx, 4) * core::f32::consts::TAU
                + age_s * (hash_unit(h, idx, 5) - 0.5) * 0.9;
            // Smoke thins as it spreads: the same soot over a growing volume.
            let thinning = 1.0 / (1.0 + 1.1 * smoke_expand);
            let opacity = smoke_alpha * thinning * (0.68 + 0.25 * hash_unit(h, idx, 6));
            push_puff(
                out,
                pos,
                puff_r,
                temp,
                opacity,
                rot,
                hash_unit(h, idx, 7),
                1,
                1.0,
            );
        }
    }

    // 3. Ground dust shock ring expanding rapidly outward.
    let ring_expand = 1.0 - exp(-age_s * 4.5);
    let ring_alpha = clamp_f32((u + 0.05) / 0.12, 0.0, 1.0) * clamp_f32((1.0 - u) / 0.45, 0.0, 1.0);
    if ring_alpha > 0.005 {
        for i in 0..n_ring {
            let idx = i as u32;
            let h = hash_combine(plume.seed, idx.wrapping_add(613));
            let base_ang = (i as f32 / n_ring as f32) * core::f32::consts::TAU;
            let theta = base_ang + (hash_unit(h, idx, 1) - 0.5) * 0.35;
            let ring_r = radius * (0.22 + 1.15 * ring_expand * (0.85 + 0.3 * hash_unit(h, idx, 2)));
            let y = radius * (0.12 + 0.18 * ring_expand * hash_unit(h, idx, 3));
            let pos = plume.origin + Vec3::new(cos(theta) * ring_r, y, sin(theta) * ring_r);
            let puff_r = radius * (0.20 + 0.32 * ring_expand) * (0.8 + 0.4 * hash_unit(h, idx, 4));
            let temp = clamp_f32(0.32 - u * 1.2, 0.0, 0.35);
            let rot = hash_unit(h, idx, 5) * core::f32::consts::TAU + age_s * 0.7;
            let opacity = ring_alpha * 0.56;
            push_puff(
                out,
                pos,
                puff_r,
                temp,
                opacity,
                rot,
                hash_unit(h, idx, 6),
                2,
                0.9,
            );
        }
    }

    // 4. Incandescent ballistic spark / ember streaks.
    let spark_alpha = clamp_f32(1.0 - u * 1.4, 0.0, 1.0);
    if spark_alpha > 0.005 {
        for i in 0..n_sparks {
            let idx = i as u32;
            let h = hash_combine(plume.seed, idx.wrapping_add(997));
            let theta = hash_unit(h, idx, 1) * core::f32::consts::TAU;
            let speed = radius * (1.8 + 2.6 * hash_unit(h, idx, 2));
            let vy = radius * (1.6 + 2.4 * hash_unit(h, idx, 3));
            let drag_t = (1.0 - exp(-age_s * 1.9)) / 1.9;
            let pos = plume.origin
                + Vec3::new(
                    cos(theta) * speed * drag_t,
                    (vy * drag_t - 4.9 * age_s * age_s).max(0.05),
                    sin(theta) * speed * drag_t,
                );
            let puff_r =
                radius * (0.045 + 0.035 * hash_unit(h, idx, 4)) * (0.5 + 0.5 * spark_alpha);
            push_puff(
                out,
                pos,
                puff_r,
                1.2,
                spark_alpha,
                0.0,
                hash_unit(h, idx, 5),
                3,
                1.0,
            );
        }
    }
}

impl Producer for BlastPlumeRenderer {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("blast-plumes");
        r.overlay(OverlaySlot::Plumes);
        r.passes(&["post.plumes"]);
        r.displayed_tick();
        r.deadline();
        r.payload(LIGHTING_PAYLOAD_BYTES);
        r.frame_buffer(1, (MAX_PUFFS * PUFF_BYTES) as u64, Stages::Vertex);
        r.look::<BlastPlume>();
        r.look::<PlumeLighting>();
        r.shader_part(1, &[1, MAX_PUFFS as u32]);
        r.shader(WGSL);

        let (verts, indices) = puff_quad_geometry();
        self.geometry = Some(r.geometry(&[VertexFormat::Float32x2], verts, Some(indices)));
        self.pipeline = Some(
            r.pipeline(
                Pipeline::new(Role::Color, "plume_vertex", &[VertexFormat::Float32x2])
                    .fragment("plume_fragment")
                    .linear()
                    .single_sample()
                    .depth_write(true)
                    .blend(Blend::Alpha)
                    .samples(0, "post.opaque_depth", Sampled::Depth),
            ),
        );
    }

    fn until(&self, view: ViewId) -> Option<Tick> {
        if self.has_live_plume_for(view) {
            Some(Tick(u64::MAX))
        } else {
            None
        }
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        let scope = out.view();
        self.last_tick = changes.tick();

        let mut lighting_changed = false;
        for (owner, value) in changes.of::<PlumeLighting>() {
            let pos = self
                .lighting_rows
                .iter()
                .position(|(s, o, _)| *s == scope && o == owner);
            match value {
                Some(&light) => {
                    if let Some(at) = pos {
                        self.lighting_rows[at].2 = light;
                    } else {
                        self.lighting_rows.push((scope, owner.clone(), light));
                    }
                    lighting_changed = true;
                }
                None => {
                    if let Some(at) = pos {
                        self.lighting_rows.remove(at);
                        lighting_changed = true;
                    }
                }
            }
        }
        if lighting_changed {
            let next = self.effective_lighting();
            if next != self.lighting {
                self.lighting = next;
                if let Some(payload) = self.lighting_payload {
                    out.update_payload(payload, &Self::encode_lighting(&self.lighting));
                }
            }
        }

        for (owner, value) in changes.of::<BlastPlume>() {
            let pos = self
                .plumes
                .iter()
                .position(|(s, o, _)| *s == scope && o == owner);
            match value {
                Some(&plume) => {
                    if let Some(at) = pos {
                        self.plumes[at].2 = plume;
                    } else {
                        self.plumes.push((scope, owner.clone(), plume));
                    }
                }
                None => {
                    if let Some(at) = pos {
                        self.plumes.remove(at);
                    }
                }
            }
        }

        // Maintain one draw record per scope that currently holds >= 1 BlastPlume.
        let desired_owner = self
            .plumes
            .iter()
            .find(|(s, _, _)| *s == scope)
            .map(|(_, o, _)| o.clone());
        let current_pos = self.drawers.iter().position(|(s, _)| *s == scope);

        match (current_pos, desired_owner) {
            (Some(at), Some(next_owner)) => {
                if self.drawers[at].1 != next_owner {
                    let old_owner = self.drawers[at].1.clone();
                    out.remove(&old_owner, 0);
                    let payload = *self
                        .lighting_payload
                        .get_or_insert_with(|| out.payload(&Self::encode_lighting(&self.lighting)));
                    out.set(&next_owner, 0, Draw::new(0).payload(payload));
                    self.drawers[at].1 = next_owner;
                }
            }
            (None, Some(next_owner)) => {
                let payload = *self
                    .lighting_payload
                    .get_or_insert_with(|| out.payload(&Self::encode_lighting(&self.lighting)));
                out.set(&next_owner, 0, Draw::new(0).payload(payload));
                self.drawers.push((scope, next_owner));
            }
            (Some(at), None) => {
                let (_, old_owner) = self.drawers.swap_remove(at);
                out.remove(&old_owner, 0);
                if self.drawers.is_empty() {
                    if let Some(payload) = self.lighting_payload.take() {
                        out.free_payload(payload);
                    }
                }
            }
            (None, None) => {}
        }
    }

    fn forget_view(&mut self, view: ViewId) {
        self.view_nonempty.retain(|(v, _)| *v != view);
    }

    fn frame(&mut self, at: &FrameAt, out: &mut FrameData<'_>) {
        self.last_tick = at.tick;
        let displayed = at.tick.0.saturating_sub(u64::from(at.phase != 1.0));
        let sub = if at.phase == 1.0 || at.tick.0 == 0 {
            0.0
        } else {
            at.phase
        };

        let mut active = Vec::new();
        for (scope, _, plume) in &self.plumes {
            if scope.is_some_and(|v| v != at.view) {
                continue;
            }
            let age_ticks = (displayed as i64 - plume.start_tick as i64) as f32 + sub;
            let dur = plume.duration_ticks.max(1) as f32;
            if age_ticks < 0.0 || age_ticks >= dur {
                continue;
            }
            active.push((*plume, age_ticks / plume.tick_hz.max(1.0), age_ticks / dur));
        }

        let prev_nonempty = self
            .view_nonempty
            .iter()
            .find(|(v, _)| *v == at.view)
            .is_some_and(|(_, nonempty)| *nonempty);

        if active.is_empty() {
            if out.fresh() || prev_nonempty {
                self.scratch.clear();
                self.scratch.resize(MAX_PUFFS * PUFF_BYTES, 0);
                out.write(1, 0, &self.scratch);
            }
            if let Some((_, flag)) = self.view_nonempty.iter_mut().find(|(v, _)| *v == at.view) {
                *flag = false;
            } else {
                self.view_nonempty.push((at.view, false));
            }
            return;
        }

        out.moving();
        let ctx = ExpandCtx {
            cam_pos: at.camera.pose.translation,
            cam_fwd: at.camera.pose.rotation.rotate(-Vec3::Z),
            fireball_lum: self.lighting.fireball_luminance,
        };
        let budget = (MAX_PUFFS / active.len()).clamp(4, 56);

        let mut puffs = Vec::with_capacity(MAX_PUFFS);
        for (plume, age_s, u) in &active {
            expand_plume(plume, *age_s, *u, budget, &ctx, &mut puffs);
        }
        if puffs.len() > MAX_PUFFS {
            puffs.truncate(MAX_PUFFS);
        }

        // Sort puffs back-to-front (farthest from camera first) for clean alpha compositing.
        shared_sort_by_key(&mut puffs, |p| p.sort_key);

        self.scratch.clear();
        self.scratch.resize(MAX_PUFFS * PUFF_BYTES, 0);
        for (i, puff) in puffs.iter().enumerate() {
            let base = i * PUFF_BYTES;
            for (k, word) in puff.data.iter().enumerate() {
                let off = base + k * 4;
                self.scratch[off..off + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        out.write(1, 0, &self.scratch);

        if let Some((_, flag)) = self.view_nonempty.iter_mut().find(|(v, _)| *v == at.view) {
            *flag = true;
        } else {
            self.view_nonempty.push((at.view, true));
        }
    }

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if role != Role::Color || pass.name() != "post.plumes" {
            return;
        }
        // When both world and view scopes have plumes, emit the shared sorted buffer once.
        let has_world = self.drawers.iter().any(|(s, _)| s.is_none());
        if pass.view().is_some() && has_world {
            return;
        }
        let (Some(pipeline), Some(geometry)) = (self.pipeline, self.geometry) else {
            return;
        };
        pass.draw(Batch::new(pipeline, geometry));
    }

    fn report(&self, _view: &ViewMath, _out: &mut Reported<'_>) {}
}
