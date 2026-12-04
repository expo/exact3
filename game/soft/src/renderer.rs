//! 120 Hz vertex-pulled `SoftRenderer` producer driving `"post.depth"`, `"sun.0..2"`, and `"post.scene"`.

use crate::cuts::{clamp_f32, safe_normalize, SoftKind, SoftTopology};
use crate::world::{SoftBodyEntry, SoftBodyHeader, SoftBodyId, SoftParticle, SoftWorld};
use exact_game_core::math::{sqrt, Vec3};
use exact_game_core::{Owner, Tick, ViewId};
use exact_game_render_core::{
    Batch, Blend, Changes, Draw, FrameAt, FrameData, GeometryId, Pass, PassTarget, PayloadId,
    Pipeline, PipelineId, Placed, Producer, Records, Registrar, Reported, Role, VertexFormat,
    ViewMath,
};
use exact_gpu_device::Stages;

const WGSL: &str = include_str!("soft.wgsl");

/// Maximum dynamic vertices buffered per view (`32,768 * 64 B = 2 MiB`).
pub const MAX_VERTICES: usize = 32_768;
const VERTEX_BYTES: usize = 64;
/// Cells along each edge of a jelly's drawn cube-sphere.
const JELLY_DIVS: usize = 8;
const JELLY_VERTS: u32 = (6 * JELLY_DIVS * JELLY_DIVS * 6) as u32;
const PAYLOAD_BYTES: usize = 128;

/// Snapshot look linking [`SoftWorld`] simulation state to [`SoftRenderer`].
#[derive(Clone, Debug, PartialEq)]
pub struct SoftSceneLook {
    pub world: SoftWorld,
}

impl SoftSceneLook {
    /// Captures an `O(1)` CoW snapshot reference of `world`.
    pub fn from_world(world: &SoftWorld) -> Self {
        Self {
            world: world.clone(),
        }
    }
}

/// Self-contained sun, fill, sky hemisphere, and height fog parameters for [`SoftRenderer`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoftLighting {
    /// Light travel vector from the sun into the scene (same convention as `Sun::direction`).
    pub sun_dir: Vec3,
    pub sun_colour: [f32; 3],
    pub sun_illuminance: f32,
    /// Light travel vector from the fill light into the scene.
    pub fill_dir: Vec3,
    pub fill_colour: [f32; 3],
    pub fill_illuminance: f32,
    pub zenith: [f32; 3],
    pub horizon: [f32; 3],
    pub ground: [f32; 3],
    pub ambient: f32,
    pub fog_density: f32,
    pub fog_falloff: f32,
    pub fog_base: f32,
}

impl Default for SoftLighting {
    fn default() -> Self {
        Self::day()
    }
}

impl SoftLighting {
    /// Clear daylight physical illuminance and sky/horizon/ground hemisphere matching `Environment::day()`.
    pub fn day() -> Self {
        Self {
            sun_dir: Vec3::new(-0.45, -0.82, -0.36),
            sun_colour: [1.0, 0.98, 0.94],
            sun_illuminance: 65_000.0,
            fill_dir: Vec3::new(0.55, -0.45, 0.65),
            fill_colour: [0.85, 0.92, 1.0],
            fill_illuminance: 14_000.0,
            zenith: [2200.0, 3800.0, 7000.0],
            horizon: [6500.0, 7500.0, 8500.0],
            ground: [2600.0, 2400.0, 2100.0],
            ambient: 1.0,
            fog_density: 0.0005,
            fog_falloff: 0.02,
            fog_base: 0.0,
        }
    }

    pub fn sun(mut self, direction: Vec3, colour: [f32; 3], illuminance: f32) -> Self {
        self.sun_dir = direction;
        self.sun_colour = colour;
        self.sun_illuminance = illuminance;
        self
    }

    pub fn fill(mut self, direction: Vec3, colour: [f32; 3], illuminance: f32) -> Self {
        self.fill_dir = direction;
        self.fill_colour = colour;
        self.fill_illuminance = illuminance;
        self
    }

    pub fn sky(
        mut self,
        zenith: [f32; 3],
        horizon: [f32; 3],
        ground: [f32; 3],
        ambient: f32,
    ) -> Self {
        self.zenith = zenith;
        self.horizon = horizon;
        self.ground = ground;
        self.ambient = ambient;
        self
    }

    pub fn fog(mut self, density: f32, falloff: f32, base: f32) -> Self {
        self.fog_density = density;
        self.fog_falloff = falloff;
        self.fog_base = base;
        self
    }

    fn encode(&self) -> [u8; PAYLOAD_BYTES] {
        let mut slots = [0.0f32; PAYLOAD_BYTES / 4];
        let to_sun = safe_normalize(-self.sun_dir);
        let to_sun = if to_sun.dot(to_sun) > 0.0 {
            to_sun
        } else {
            Vec3::Y
        };
        slots[0..4].copy_from_slice(&[to_sun.x, to_sun.y, to_sun.z, self.sun_illuminance.max(0.0)]);
        slots[4..7].copy_from_slice(&self.sun_colour);

        let to_fill = safe_normalize(-self.fill_dir);
        let to_fill = if to_fill.dot(to_fill) > 0.0 {
            to_fill
        } else {
            Vec3::Y
        };
        slots[8..12].copy_from_slice(&[
            to_fill.x,
            to_fill.y,
            to_fill.z,
            self.fill_illuminance.max(0.0),
        ]);
        slots[12..15].copy_from_slice(&self.fill_colour);

        slots[16..19].copy_from_slice(&self.zenith);
        slots[19] = self.ambient.max(0.0);
        slots[20..23].copy_from_slice(&self.horizon);
        slots[23] = self.fog_density.max(0.0);
        slots[24..27].copy_from_slice(&self.ground);
        slots[27] = self.fog_falloff.max(0.0);
        slots[28] = self.fog_base;

        let mut out = [0u8; PAYLOAD_BYTES];
        for (i, v) in slots.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        out
    }
}

#[derive(Clone, Copy)]
struct SoftPipelines {
    base_depth: PipelineId,
    proc_depth: PipelineId,
    proc_shadow: PipelineId,
    base_color: PipelineId,
    proc_color: PipelineId,
}

#[derive(Clone)]
struct BodyRenderLayout {
    id: SoftBodyId,
    entry: SoftBodyEntry,
    header: SoftBodyHeader,
    vert_offset: u32,
    vert_count: u32,
    change_rev: u64,
    is_rope: bool,
}

struct ViewFrameState {
    view: ViewId,
    last_cam_pos: Vec3,
    body_revs: Vec<(SoftBodyId, u64, u32)>,
}

/// Producer that pulls interpolated meshes & ribbons from a per-view `frame_buffer(1)`.
#[derive(Default)]
pub struct SoftRenderer {
    pipelines: Option<SoftPipelines>,
    dummy: Option<GeometryId>,
    light_payload: Option<PayloadId>,
    lighting: SoftLighting,
    owner: Option<Owner>,
    scene: Option<SoftSceneLook>,
    layouts: Vec<BodyRenderLayout>,
    next_body_rev: u64,
    vertex_count: u32,
    any_awake: bool,
    has_ropes: bool,
    views: Vec<ViewFrameState>,
    bytes_scratch: Vec<u8>,
    particles_scratch: Vec<SoftParticle>,
    pos_scratch: Vec<Vec3>,
    normal_scratch: Vec<Vec3>,
}

impl SoftRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn vertex_count(&self) -> u32 {
        self.vertex_count
    }

    pub fn any_awake(&self) -> bool {
        self.any_awake
    }

    fn rebuild_layouts(&mut self) {
        let mut next_layouts = Vec::new();
        let mut cursor = 0u32;
        let mut any_awake = false;
        let mut has_ropes = false;

        if let Some(scene) = &self.scene {
            let world = &scene.world;
            for (id, &entry) in world.state.bodies.iter() {
                let header = world.state.read_header(&entry);
                if !header.visible {
                    continue;
                }
                let topo = &world.state.cuts[entry.cut_idx as usize];
                let raw_verts = match header.kind {
                    SoftKind::Jelly if topo.rest_positions.len() == 27 => JELLY_VERTS,
                    SoftKind::Cloth | SoftKind::Jelly => (topo.triangles.len() * 3) as u32,
                    SoftKind::Rope => (topo.rope_segments.len() * 6) as u32,
                };
                if raw_verts == 0 {
                    continue;
                }
                if cursor + raw_verts > MAX_VERTICES as u32 {
                    break;
                }
                let prev = self.layouts.iter().find(|old| old.id == *id);
                let unchanged_sleeper = prev.is_some_and(|old| {
                    old.entry == entry
                        && old.vert_offset == cursor
                        && old.vert_count == raw_verts
                        && old.header.asleep
                        && header.asleep
                        && old.header == header
                });
                let change_rev = if unchanged_sleeper {
                    prev.unwrap().change_rev
                } else {
                    self.next_body_rev += 1;
                    self.next_body_rev
                };

                any_awake |= !header.asleep || header.wake_requested;
                has_ropes |= header.kind == SoftKind::Rope;

                next_layouts.push(BodyRenderLayout {
                    id: *id,
                    entry,
                    header,
                    vert_offset: cursor,
                    vert_count: raw_verts,
                    change_rev,
                    is_rope: header.kind == SoftKind::Rope,
                });
                cursor += raw_verts;
            }
        }

        self.layouts = next_layouts;
        self.vertex_count = cursor;
        self.any_awake = any_awake;
        self.has_ropes = has_ropes;
    }
}

impl Producer for SoftRenderer {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("soft");
        r.look::<SoftSceneLook>();
        r.look::<SoftLighting>();
        r.payload(PAYLOAD_BYTES);
        r.frame_buffer(1, (MAX_VERTICES * VERTEX_BYTES) as u64, Stages::Vertex);
        r.deadline();
        r.passes(&[]);
        r.shader_part(1, &[1]);
        r.shader(WGSL);

        self.dummy = Some(r.geometry(&[VertexFormat::Float32], vec![0; 4], None));
        let base_depth = r.pipeline(Pipeline::new(
            Role::DepthOnly,
            "soft_base_depth_vertex",
            &[VertexFormat::Float32],
        ));
        let proc_depth =
            r.pipeline(Pipeline::new(Role::DepthOnly, "soft_depth_vertex", &[]).procedural());
        let proc_shadow = r.pipeline(
            Pipeline::new(Role::DepthOnly, "soft_depth_vertex", &[])
                .procedural()
                .depth_bias(0, -1.5),
        );
        let base_color = r.pipeline(
            Pipeline::new(
                Role::Color,
                "soft_base_color_vertex",
                &[VertexFormat::Float32],
            )
            .fragment("soft_fragment")
            .linear(),
        );
        let proc_color = r.pipeline(
            Pipeline::new(Role::Color, "soft_color_vertex", &[])
                .procedural()
                .fragment("soft_fragment")
                .blend(Blend::Opaque)
                .depth_write(true)
                .linear(),
        );

        self.pipelines = Some(SoftPipelines {
            base_depth,
            proc_depth,
            proc_shadow,
            base_color,
            proc_color,
        });
    }

    fn until(&self, _view: ViewId) -> Option<Tick> {
        if self.any_awake {
            Some(Tick(u64::MAX))
        } else {
            None
        }
    }

    fn forget_view(&mut self, view: ViewId) {
        self.views.retain(|v| v.view != view);
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        if out.view().is_some() {
            return;
        }
        if changes.starts_over() {
            self.views.clear();
        }

        let mut lighting_changed = false;
        for (_, value) in changes.of::<SoftLighting>() {
            self.lighting = value.copied().unwrap_or_default();
            lighting_changed = true;
        }

        let mut scene_changed = false;
        for (owner, value) in changes.of::<SoftSceneLook>() {
            match value {
                Some(scene) => {
                    self.owner = Some(owner.clone());
                    self.scene = Some(scene.clone());
                }
                None => {
                    if self.owner.as_ref() == Some(owner) {
                        out.remove(owner, 0);
                        self.owner = None;
                    }
                    self.scene = None;
                }
            }
            scene_changed = true;
        }

        let payload = match self.light_payload {
            Some(p) => {
                if lighting_changed {
                    out.update_payload(p, &self.lighting.encode());
                }
                p
            }
            None => {
                let p = out.payload(&self.lighting.encode());
                self.light_payload = Some(p);
                scene_changed = true;
                p
            }
        };

        if scene_changed {
            self.rebuild_layouts();
            if let Some(owner) = &self.owner {
                if self.vertex_count > 0 {
                    out.set(
                        owner,
                        0,
                        Draw::new(0).payload(payload).count(self.vertex_count),
                    );
                } else {
                    out.remove(owner, 0);
                }
            }
        }
    }

    fn frame(&mut self, at: &FrameAt, out: &mut FrameData<'_>) {
        if self.any_awake {
            out.moving();
        }
        if self.vertex_count == 0 {
            return;
        }
        let Some(scene) = &self.scene else {
            return;
        };

        let phase = clamp_f32(at.phase, 0.0, 1.0);
        let phase_bits = phase.to_bits();
        let cam_pos = at.camera.pose.translation;
        let fresh = out.fresh();

        let view_idx = match self.views.iter().position(|v| v.view == at.view) {
            Some(i) => i,
            None => {
                self.views.push(ViewFrameState {
                    view: at.view,
                    last_cam_pos: cam_pos,
                    body_revs: Vec::new(),
                });
                self.views.len() - 1
            }
        };
        if fresh {
            self.views[view_idx].body_revs.clear();
        }
        let cam_moved = self.views[view_idx].last_cam_pos != cam_pos;
        let mut pins_dummy = Vec::new();

        for layout in &self.layouts {
            let body_was = self.views[view_idx]
                .body_revs
                .iter()
                .find(|(id, ..)| *id == layout.id)
                .copied();
            let same_body = body_was.is_some_and(|(_, rev, pbits)| {
                rev == layout.change_rev
                    && (layout.header.asleep || pbits == phase_bits)
                    && !(layout.is_rope && cam_moved)
            });
            if !fresh && same_body {
                continue;
            }

            let h = &layout.header;
            scene.world.state.read_slab(
                &layout.entry,
                &mut pins_dummy,
                &mut self.particles_scratch,
            );
            let topo = &scene.world.state.cuts[layout.entry.cut_idx as usize];
            let eff_phase = if h.asleep { 1.0 } else { phase };

            self.pos_scratch.clear();
            for p in &self.particles_scratch {
                let p_draw = p.prev_tick_pos + (p.pos - p.prev_tick_pos) * eff_phase;
                self.pos_scratch.push(p_draw);
            }

            self.bytes_scratch.clear();
            match h.kind {
                SoftKind::Jelly if self.pos_scratch.len() == 27 => {
                    encode_jelly_body(h, topo, &self.pos_scratch, &mut self.bytes_scratch);
                }
                SoftKind::Cloth | SoftKind::Jelly => {
                    encode_mesh_body(
                        h,
                        topo,
                        &self.pos_scratch,
                        &mut self.normal_scratch,
                        &mut self.bytes_scratch,
                    );
                }
                SoftKind::Rope => {
                    encode_rope_body(h, topo, &self.pos_scratch, cam_pos, &mut self.bytes_scratch);
                }
            }

            let offset_bytes = u64::from(layout.vert_offset) * VERTEX_BYTES as u64;
            out.write(1, offset_bytes, &self.bytes_scratch);

            if let Some(slot) = self.views[view_idx]
                .body_revs
                .iter_mut()
                .find(|(id, ..)| *id == layout.id)
            {
                slot.1 = layout.change_rev;
                slot.2 = phase_bits;
            } else {
                self.views[view_idx]
                    .body_revs
                    .push((layout.id, layout.change_rev, phase_bits));
            }
        }

        let live_ids = &self.layouts;
        self.views[view_idx]
            .body_revs
            .retain(|(id, ..)| live_ids.iter().any(|l| l.id == *id));
        self.views[view_idx].last_cam_pos = cam_pos;
    }

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if self.vertex_count == 0 {
            return;
        }
        let (Some(pipelines), Some(dummy)) = (self.pipelines, self.dummy) else {
            return;
        };
        match role {
            Role::DepthOnly => {
                let shadow = matches!(pass.name(), "sun.0" | "sun.1" | "sun.2");
                let proc_pipe = if shadow {
                    pipelines.proc_shadow
                } else {
                    pipelines.proc_depth
                };
                pass.draw(Batch::new(pipelines.base_depth, dummy).counted(proc_pipe, 1));
            }
            Role::Color => {
                if !matches!(pass.target(), PassTarget::Linear(..)) {
                    return;
                }
                pass.draw(Batch::new(pipelines.base_color, dummy).counted(pipelines.proc_color, 1));
            }
            _ => {}
        }
    }

    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        let Some(scene) = &self.scene else {
            return;
        };
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        let mut any = false;
        for layout in &self.layouts {
            let h = &layout.header;
            lo = Vec3::new(
                lo.x.min(h.bounds_min.x),
                lo.y.min(h.bounds_min.y),
                lo.z.min(h.bounds_min.z),
            );
            hi = Vec3::new(
                hi.x.max(h.bounds_max.x),
                hi.y.max(h.bounds_max.y),
                hi.z.max(h.bounds_max.z),
            );
            any = true;
        }
        if !any || scene.world.body_count() == 0 {
            return;
        }
        out.each(|posed| {
            let mut min_x = f32::MAX;
            let mut min_y = f32::MAX;
            let mut max_x = f32::MIN;
            let mut max_y = f32::MIN;
            let mut best_d = 0.0f32;
            let mut ok = false;
            for sx in [lo.x, hi.x] {
                for sy in [lo.y, hi.y] {
                    for sz in [lo.z, hi.z] {
                        if let Some([px, py, d]) = view.project(Vec3::new(sx, sy, sz)) {
                            min_x = min_x.min(px);
                            min_y = min_y.min(py);
                            max_x = max_x.max(px);
                            max_y = max_y.max(py);
                            best_d = best_d.max(d);
                            ok = true;
                        }
                    }
                }
            }
            if ok && posed.record.count.unwrap_or(0) > 0 {
                Some(Placed::new([min_x, min_y, max_x, max_y], best_d))
            } else {
                None
            }
        });
    }
}

#[inline]
fn pack_meta(border: f32, translucency: f32, roughness: f32, kind: SoftKind) -> u32 {
    let q = |x: f32, max_val: f32| -> u32 {
        let norm = clamp_f32(x, 0.0, max_val) / max_val;
        ((norm * 255.0 + 0.5) as u32).min(255)
    };
    q(border, 1.0)
        | (q(translucency, 2.0) << 8)
        | (q(roughness, 1.0) << 16)
        | ((kind as u32 & 0xff) << 24)
}

struct VertexSpec {
    pos: Vec3,
    normal: Vec3,
    uv: [f32; 2],
    color: [f32; 4],
    trim_color: [f32; 4],
    meta: u32,
}

#[inline]
fn push_vertex(out: &mut Vec<u8>, v: VertexSpec) {
    let slots = [
        v.pos.x,
        v.pos.y,
        v.pos.z,
        v.uv[0],
        v.normal.x,
        v.normal.y,
        v.normal.z,
        v.uv[1],
        v.color[0],
        v.color[1],
        v.color[2],
        v.color[3],
        v.trim_color[0],
        v.trim_color[1],
        v.trim_color[2],
    ];
    for val in slots {
        out.extend_from_slice(&val.to_le_bytes());
    }
    out.extend_from_slice(&v.meta.to_le_bytes());
}

fn encode_mesh_body(
    header: &SoftBodyHeader,
    topo: &SoftTopology,
    positions: &[Vec3],
    normals: &mut Vec<Vec3>,
    out: &mut Vec<u8>,
) {
    normals.clear();
    normals.resize(positions.len(), Vec3::ZERO);

    for tri in &topo.triangles {
        let [i0, i1, i2] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        let area_n = (positions[i1] - positions[i0]).cross(positions[i2] - positions[i0]);
        normals[i0] += area_n;
        normals[i1] += area_n;
        normals[i2] += area_n;
    }

    for n in normals.iter_mut() {
        let unit = safe_normalize(*n);
        *n = if unit.dot(unit) > 0.0 { unit } else { Vec3::Y };
    }

    out.reserve(topo.triangles.len() * 3 * VERTEX_BYTES);
    for tri in &topo.triangles {
        for &vid in tri {
            let i = vid as usize;
            let uv = topo.uvs[i];
            let meta = pack_meta(
                topo.border[i],
                header.translucency,
                header.roughness,
                header.kind,
            );
            push_vertex(
                out,
                VertexSpec {
                    pos: positions[i],
                    normal: normals[i],
                    uv,
                    color: header.color,
                    trim_color: header.trim_color,
                    meta,
                },
            );
        }
    }
}

/// Quadratic Lagrange weights at lattice coordinates -1, 0 and 1.
#[inline]
fn lagrange3(u: f32) -> [f32; 3] {
    [0.5 * u * (u - 1.0), 1.0 - u * u, 0.5 * u * (u + 1.0)]
}

/// The point at lattice coordinates `u` of a 3x3x3 jelly, interpolated
/// tri-quadratically through its particles, and the same blend of `border`.
fn jelly_point(positions: &[Vec3], border: &[f32], u: Vec3) -> (Vec3, f32) {
    let (wx, wy, wz) = (lagrange3(u.x), lagrange3(u.y), lagrange3(u.z));
    let mut p = Vec3::ZERO;
    let mut b = 0.0;
    for iz in 0..3 {
        for iy in 0..3 {
            let wyz = wy[iy] * wz[iz];
            for ix in 0..3 {
                let w = wx[ix] * wyz;
                let i = iz * 9 + iy * 3 + ix;
                p += positions[i] * w;
                b += border[i] * w;
            }
        }
    }
    (p, b)
}

/// Lattice coordinates of the rounded cushion's surface in the direction of
/// the cube point `c`: a superellipsoid of exponent 4, so faces stay broad and
/// the edges round off.
fn jelly_rest(c: Vec3) -> Vec3 {
    let q = Vec3::new(c.x * c.x, c.y * c.y, c.z * c.z);
    let n4 = sqrt(sqrt(q.x * q.x + q.y * q.y + q.z * q.z));
    if n4 > 1.0e-12 {
        c / n4
    } else {
        Vec3::ZERO
    }
}

fn jelly_face_point(face: usize, a: f32, b: f32) -> Vec3 {
    let s = if face & 1 == 0 { 1.0 } else { -1.0 };
    match face >> 1 {
        0 => Vec3::new(s, a, b),
        1 => Vec3::new(b, s, a),
        _ => Vec3::new(a, b, s),
    }
}

/// A jelly drawn as a smooth cube-sphere carried by its 27 particles.
///
/// The particles are a coarse lattice for the solver; drawn as its own 48
/// triangles the cushion is a cut gem. The surface interpolates the lattice
/// tri-quadratically, so it squashes and wobbles with the solver while staying
/// round, and its normals come from that surface rather than its facets.
fn encode_jelly_body(
    header: &SoftBodyHeader,
    topo: &SoftTopology,
    positions: &[Vec3],
    out: &mut Vec<u8>,
) {
    const N: usize = JELLY_DIVS;
    const E: f32 = 0.5 / N as f32;
    let centre = positions[13];
    let surf = |face: usize, a: f32, b: f32| {
        jelly_point(positions, &topo.border, jelly_rest(jelly_face_point(face, a, b)))
    };
    let mut grid = [(Vec3::ZERO, Vec3::ZERO, 0.0f32); (N + 1) * (N + 1)];
    out.reserve(JELLY_VERTS as usize * VERTEX_BYTES);
    for face in 0..6 {
        for j in 0..=N {
            for i in 0..=N {
                let a = -1.0 + 2.0 * i as f32 / N as f32;
                let b = -1.0 + 2.0 * j as f32 / N as f32;
                let (p, border) = surf(face, a, b);
                let da = surf(face, a + E, b).0 - surf(face, a - E, b).0;
                let db = surf(face, a, b + E).0 - surf(face, a, b - E).0;
                let mut n = safe_normalize(da.cross(db));
                if n.dot(p - centre) < 0.0 {
                    n = -n;
                }
                grid[j * (N + 1) + i] = (p, n, border);
            }
        }
        for j in 0..N {
            for i in 0..N {
                let k = j * (N + 1) + i;
                let quad = [k, k + 1, k + N + 2, k + N + 1];
                let (p0, p1, p2) = (grid[quad[0]].0, grid[quad[1]].0, grid[quad[2]].0);
                let outward = (p1 - p0).cross(p2 - p0).dot(grid[quad[0]].1) >= 0.0;
                let tris = if outward {
                    [quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]
                } else {
                    [quad[0], quad[2], quad[1], quad[0], quad[3], quad[2]]
                };
                for g in tris {
                    let (pos, normal, border) = grid[g];
                    push_vertex(
                        out,
                        VertexSpec {
                            pos,
                            normal,
                            uv: [0.5, 0.5],
                            color: header.color,
                            trim_color: header.trim_color,
                            meta: pack_meta(
                                border,
                                header.translucency,
                                header.roughness,
                                header.kind,
                            ),
                        },
                    );
                }
            }
        }
    }
}

fn encode_rope_body(
    header: &SoftBodyHeader,
    topo: &SoftTopology,
    positions: &[Vec3],
    cam_pos: Vec3,
    out: &mut Vec<u8>,
) {
    let half_w = header.rope_half_width.max(0.01);
    let seg_count = topo.rope_segments.len();
    out.reserve(seg_count * 6 * VERTEX_BYTES);

    let seg_frame = |a: Vec3, b: Vec3| -> (Vec3, Vec3) {
        let dir = safe_normalize(b - a);
        let mid = (a + b) * 0.5;
        let to_cam = safe_normalize(cam_pos - mid);
        let cam = if to_cam.dot(to_cam) > 0.0 {
            to_cam
        } else {
            Vec3::Z
        };
        let side_raw = dir.cross(cam);
        let side = if side_raw.dot(side_raw) > 1.0e-8 {
            safe_normalize(side_raw)
        } else {
            let fallback = dir.cross(Vec3::X);
            if fallback.dot(fallback) > 1.0e-8 {
                safe_normalize(fallback)
            } else {
                Vec3::Z
            }
        };
        let front = safe_normalize(side.cross(dir));
        (side, if front.dot(front) > 0.0 { front } else { cam })
    };

    for seg in &topo.rope_segments {
        let [ia, ib] = [seg[0] as usize, seg[1] as usize];
        let a = positions[ia];
        let b = positions[ib];
        let (side, front) = seg_frame(a, b);
        let n_left = safe_normalize(front - side * 0.45);
        let n_right = safe_normalize(front + side * 0.45);

        let v0 = topo.uvs[ia][1];
        let v1 = topo.uvs[ib][1];
        let m0 = pack_meta(
            topo.border[ia],
            header.translucency,
            header.roughness,
            SoftKind::Rope,
        );
        let m1 = pack_meta(
            topo.border[ib],
            header.translucency,
            header.roughness,
            SoftKind::Rope,
        );

        let a_l = a - side * half_w;
        let a_r = a + side * half_w;
        let b_l = b - side * half_w;
        let b_r = b + side * half_w;

        let vert = |pos: Vec3, normal: Vec3, u: f32, v: f32, meta: u32| VertexSpec {
            pos,
            normal,
            uv: [u, v],
            color: header.color,
            trim_color: header.trim_color,
            meta,
        };

        // Triangle 1: a_l -> a_r -> b_r
        push_vertex(out, vert(a_l, n_left, 0.0, v0, m0));
        push_vertex(out, vert(a_r, n_right, 1.0, v0, m0));
        push_vertex(out, vert(b_r, n_right, 1.0, v1, m1));

        // Triangle 2: a_l -> b_r -> b_l
        push_vertex(out, vert(a_l, n_left, 0.0, v0, m0));
        push_vertex(out, vert(b_r, n_right, 1.0, v1, m1));
        push_vertex(out, vert(b_l, n_left, 0.0, v1, m1));
    }
}
