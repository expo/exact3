//! Opt-in procedural PBR prairie and rutted dirt-road terrain producer
//! (LLP 1228.003 D1). Leaf crate (`0 B` when unused, `P9`).
#![forbid(unsafe_code)]

mod road;
pub use road::{RoadProfile, ROAD_PROFILE_WGSL};

#[cfg(not(exact_baked_shaders))]
use exact_game_3d::{shadow_receiver_wgsl, CLOUD_SHADOW_WGSL};
use exact_game_3d::{SceneLighting, SHADOW_PASSES};
use exact_game_core::math::Vec3;
use exact_game_core::{components, Owner, Tick, ViewId};
use exact_game_render_core::{
    Batch, Changes, Draw, Filter, GeometryId, Pass, PassTarget, PayloadId, Pipeline, PipelineId,
    Producer, Records, Registrar, Reported, Role, Sampled, VertexFormat, ViewMath,
};

const PAYLOAD_BYTES: usize = 16 * 16; // 16 vec4f = 256 bytes

/// World-scope procedural prairie and dirt-road terrain parameters.
///
/// Construct via [`TerrainPatch::from_lighting`] from the scene's authoritative
/// [`SceneLighting`] (`P12`, zero `E0253`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainPatch {
    pub toward_sun: [f32; 3],
    pub sun_illuminance: f32,
    pub sun_colour: [f32; 3],
    pub fill_toward: [f32; 3],
    pub fill_illuminance: f32,
    pub fill_colour: [f32; 3],
    pub zenith: [f32; 3],
    pub horizon: [f32; 3],
    pub ground: [f32; 3],
    pub ambient: f32,
    pub cloud_packed: [[f32; 4]; 3],
    pub road: RoadProfile,
    /// Linear albedo of dry compacted dirt road.
    pub road_colour: [f32; 3],
    /// Linear albedo of darker compressed wheel ruts.
    pub rut_colour: [f32; 3],
    /// Linear albedo of prairie soil & wheat stubble under the foliage field.
    pub soil_colour: [f32; 3],
    /// Linear albedo of dusty roadside grass/weed verge.
    pub verge_colour: [f32; 3],
}

impl TerrainPatch {
    /// Builds a [`TerrainPatch`] bound to the scene's single authoritative [`SceneLighting`].
    pub fn from_lighting(lighting: &SceneLighting, road: RoadProfile) -> Self {
        let toward_sun = (-lighting.sun.direction).normalize_or_zero();
        let fill_toward = (-lighting.fill.direction).normalize_or_zero();
        Self {
            toward_sun: [toward_sun.x, toward_sun.y, toward_sun.z],
            sun_illuminance: lighting.sun.illuminance,
            sun_colour: lighting.sun.colour,
            fill_toward: [fill_toward.x, fill_toward.y, fill_toward.z],
            fill_illuminance: lighting.fill.illuminance,
            fill_colour: lighting.fill.colour,
            zenith: lighting.environment.zenith,
            horizon: lighting.environment.horizon,
            ground: lighting.environment.ground,
            ambient: lighting.environment.ambient,
            cloud_packed: lighting.cloud_shadow.packed(),
            road,
            road_colour: [0.23, 0.165, 0.11],
            rut_colour: [0.105, 0.072, 0.048],
            soil_colour: [0.20, 0.145, 0.068],
            verge_colour: [0.22, 0.19, 0.082],
        }
    }

    fn encode(&self) -> [u8; PAYLOAD_BYTES] {
        let r = self.road.packed();
        let slots: [[f32; 4]; 16] = [
            [
                self.toward_sun[0],
                self.toward_sun[1],
                self.toward_sun[2],
                self.sun_illuminance.max(0.0),
            ],
            [
                self.sun_colour[0],
                self.sun_colour[1],
                self.sun_colour[2],
                0.0,
            ],
            [
                self.fill_toward[0],
                self.fill_toward[1],
                self.fill_toward[2],
                self.fill_illuminance.max(0.0),
            ],
            [
                self.fill_colour[0],
                self.fill_colour[1],
                self.fill_colour[2],
                0.0,
            ],
            [
                self.zenith[0],
                self.zenith[1],
                self.zenith[2],
                self.ambient.max(0.0),
            ],
            [self.horizon[0], self.horizon[1], self.horizon[2], 0.0],
            [self.ground[0], self.ground[1], self.ground[2], 0.0],
            self.cloud_packed[0],
            self.cloud_packed[1],
            self.cloud_packed[2],
            r[0],
            r[1],
            [
                self.road_colour[0],
                self.road_colour[1],
                self.road_colour[2],
                0.0,
            ],
            [
                self.rut_colour[0],
                self.rut_colour[1],
                self.rut_colour[2],
                0.0,
            ],
            [
                self.soil_colour[0],
                self.soil_colour[1],
                self.soil_colour[2],
                0.0,
            ],
            [
                self.verge_colour[0],
                self.verge_colour[1],
                self.verge_colour[2],
                0.0,
            ],
        ];
        let mut out = [0u8; PAYLOAD_BYTES];
        for (i, v) in slots.iter().enumerate() {
            for (j, f) in v.iter().enumerate() {
                let at = (i * 4 + j) * 4;
                out[at..at + 4].copy_from_slice(&f.to_le_bytes());
            }
        }
        out
    }
}

components! { looks: [TerrainPatch], }
pub use self::list as terrain_list;

#[cfg(not(exact_baked_shaders))]
const TERRAIN_WGSL: &str = include_str!("terrain.wgsl");
/// Deterministic shader-source version pinned to the combined `fnv1a` digest
/// across `cascades in 0..=3` by normal-build unit tests (`LLP 1233.000` D1.4).
pub(crate) const TERRAIN_SHADER_VERSION: u32 = 0xa00d_11af;

/// Maximum grid vertices admitted by [`ProceduralTerrain`] (matching `Shape::try_heightfield_bounds`).
pub const MAX_TERRAIN_VERTICES: usize = 4_000_000;

/// Direct procedural terrain producer receiving `"sun.0..cascades"` shadows and
/// writing `"post.depth"` (never `"sun.*"`).
pub struct ProceduralTerrain {
    cascades: u32,
    min_xz: [f32; 2],
    max_xz: [f32; 2],
    seg_x: u32,
    seg_z: u32,
    road: RoadProfile,
    geometry: Option<GeometryId>,
    depth_pipeline: Option<PipelineId>,
    color_pipeline: Option<PipelineId>,
    shadow_pipeline: Option<PipelineId>,
    payload: Option<PayloadId>,
    held: Option<(Owner, TerrainPatch)>,
}

impl ProceduralTerrain {
    /// Creates a validated terrain producer configured for `cascades` (`0..=3`),
    /// returning `Err` on invalid bounds, overflowing spans/step sizes, or oversized grids.
    pub fn try_new(
        cascades: u32,
        min_xz: [f32; 2],
        max_xz: [f32; 2],
        seg_x: u32,
        seg_z: u32,
        road: RoadProfile,
    ) -> Result<Self, String> {
        if cascades > 3 {
            return Err("ProceduralTerrain cascades must be 0..=3".into());
        }
        if !(min_xz[0].is_finite()
            && min_xz[1].is_finite()
            && max_xz[0].is_finite()
            && max_xz[1].is_finite()
            && max_xz[0] > min_xz[0]
            && max_xz[1] > min_xz[1])
        {
            return Err("ProceduralTerrain requires finite min_xz < max_xz".into());
        }
        let span_x = max_xz[0] - min_xz[0];
        let span_z = max_xz[1] - min_xz[1];
        if !(span_x.is_finite() && span_z.is_finite() && span_x > 0.0 && span_z > 0.0) {
            return Err("ProceduralTerrain requires finite positive XZ spans".into());
        }
        if seg_x < 1 || seg_z < 1 {
            return Err("ProceduralTerrain requires seg_x >= 1 and seg_z >= 1".into());
        }
        let nx = usize::try_from(seg_x)
            .ok()
            .and_then(|s| s.checked_add(1))
            .ok_or_else(|| "ProceduralTerrain seg_x overflows".to_string())?;
        let nz = usize::try_from(seg_z)
            .ok()
            .and_then(|s| s.checked_add(1))
            .ok_or_else(|| "ProceduralTerrain seg_z overflows".to_string())?;
        let vertex_count = nx
            .checked_mul(nz)
            .ok_or_else(|| "ProceduralTerrain vertex count overflows".to_string())?;
        if vertex_count > MAX_TERRAIN_VERTICES || vertex_count > u32::MAX as usize {
            return Err(format!(
                "ProceduralTerrain vertex count {vertex_count} exceeds limit {MAX_TERRAIN_VERTICES}"
            ));
        }
        let _index_count = (seg_x as usize)
            .checked_mul(seg_z as usize)
            .and_then(|q| q.checked_mul(6))
            .ok_or_else(|| "ProceduralTerrain index count overflows".to_string())?;
        let dx = span_x / seg_x as f32;
        let dz = span_z / seg_z as f32;
        if !(dx.is_finite()
            && dz.is_finite()
            && dx > 0.0
            && dz > 0.0
            && (2.0 * dx).is_finite()
            && (2.0 * dz).is_finite())
        {
            return Err("ProceduralTerrain step size dx/dz must be finite and positive".into());
        }
        // Check worst-case coordinate expressions (`min + dz * seg`, `span_x * 2`, etc.) stay finite.
        if !(min_xz[0] + dx * seg_x as f32).is_finite()
            || !(min_xz[1] + dz * seg_z as f32).is_finite()
        {
            return Err("ProceduralTerrain grid coordinates must remain finite".into());
        }
        road.validate()?;
        Ok(Self {
            cascades,
            min_xz,
            max_xz,
            seg_x,
            seg_z,
            road,
            geometry: None,
            depth_pipeline: None,
            color_pipeline: None,
            shadow_pipeline: None,
            payload: None,
            held: None,
        })
    }

    /// Creates a terrain producer configured for `cascades` (`0..=3`) matching `Solids::shadows`.
    pub fn new(
        cascades: u32,
        min_xz: [f32; 2],
        max_xz: [f32; 2],
        seg_x: u32,
        seg_z: u32,
        road: RoadProfile,
    ) -> Self {
        Self::try_new(cascades, min_xz, max_xz, seg_x, seg_z, road)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn try_build_mesh(&self) -> Result<(Vec<u8>, Vec<u32>), String> {
        let nx = usize::try_from(self.seg_x)
            .ok()
            .and_then(|s| s.checked_add(1))
            .ok_or_else(|| "terrain seg_x overflows".to_string())?;
        let nz = usize::try_from(self.seg_z)
            .ok()
            .and_then(|s| s.checked_add(1))
            .ok_or_else(|| "terrain seg_z overflows".to_string())?;
        let vertex_count = nx
            .checked_mul(nz)
            .filter(|&n| n <= MAX_TERRAIN_VERTICES && n <= u32::MAX as usize)
            .ok_or_else(|| "terrain vertex count overflows".to_string())?;
        let nx_u32 = u32::try_from(nx).map_err(|_| "terrain nx exceeds u32".to_string())?;
        let span_x = self.max_xz[0] - self.min_xz[0];
        let span_z = self.max_xz[1] - self.min_xz[1];
        let dx = span_x / self.seg_x as f32;
        let dz = span_z / self.seg_z as f32;
        if !(span_x.is_finite()
            && span_z.is_finite()
            && dx.is_finite()
            && dz.is_finite()
            && dx > 0.0
            && dz > 0.0)
        {
            return Err("terrain span or step size is non-finite".into());
        }
        let mut heights = vec![0.0f32; vertex_count];
        for iz in 0..nz {
            let z = self.min_xz[1] + dz * iz as f32;
            for ix in 0..nx {
                let x = self.min_xz[0] + dx * ix as f32;
                let y = self.road.elevation(x, z);
                if !(x.is_finite() && y.is_finite() && z.is_finite()) {
                    return Err("terrain vertex coordinate is non-finite".into());
                }
                heights[iz * nx + ix] = y;
            }
        }
        let mut vertices = Vec::with_capacity(vertex_count * 24);
        for iz in 0..nz {
            let z = self.min_xz[1] + dz * iz as f32;
            let zm = iz.saturating_sub(1);
            let zp = (iz + 1).min(nz - 1);
            let span_z_step = ((zp - zm) as f32 * dz).max(1e-5);
            for ix in 0..nx {
                let x = self.min_xz[0] + dx * ix as f32;
                let xm = ix.saturating_sub(1);
                let xp = (ix + 1).min(nx - 1);
                let span_x_step = ((xp - xm) as f32 * dx).max(1e-5);
                let y = heights[iz * nx + ix];
                let dydx = (heights[iz * nx + xp] - heights[iz * nx + xm]) / span_x_step;
                let dydz = (heights[zp * nx + ix] - heights[zm * nx + ix]) / span_z_step;
                let n = Vec3::new(-dydx, 1.0, -dydz).normalize_or_zero();
                for f in [x, y, z, n.x, n.y, n.z] {
                    vertices.extend_from_slice(&f.to_le_bytes());
                }
            }
        }
        let index_count = (self.seg_x as usize)
            .checked_mul(self.seg_z as usize)
            .and_then(|q| q.checked_mul(6))
            .ok_or_else(|| "terrain index count overflows".to_string())?;
        let mut indices = Vec::with_capacity(index_count);
        for iz in 0..self.seg_z {
            let row_base = iz
                .checked_mul(nx_u32)
                .ok_or_else(|| "terrain index row overflows u32".to_string())?;
            for ix in 0..self.seg_x {
                let a = row_base
                    .checked_add(ix)
                    .ok_or_else(|| "terrain index overflows u32".to_string())?;
                let b = a
                    .checked_add(1)
                    .ok_or_else(|| "terrain index overflows u32".to_string())?;
                let c = a
                    .checked_add(nx_u32)
                    .ok_or_else(|| "terrain index overflows u32".to_string())?;
                let d = c
                    .checked_add(1)
                    .ok_or_else(|| "terrain index overflows u32".to_string())?;
                indices.extend([a, c, b, b, c, d]);
            }
        }
        Ok((vertices, indices))
    }

    fn build_mesh(&self) -> (Vec<u8>, Vec<u32>) {
        self.try_build_mesh().unwrap_or_else(|err| panic!("{err}"))
    }

    #[cfg(not(exact_baked_shaders))]
    pub(crate) fn shader_source(cascades: u32) -> String {
        let mut s = String::with_capacity(4096);
        s.push_str(CLOUD_SHADOW_WGSL);
        s.push('\n');
        s.push_str(ROAD_PROFILE_WGSL);
        s.push('\n');
        s.push_str(&shadow_receiver_wgsl(cascades));
        s.push('\n');
        s.push_str(TERRAIN_WGSL);
        s
    }
}

impl Producer for ProceduralTerrain {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("procedural-terrain");
        r.look::<TerrainPatch>();
        r.displayed_tick();
        r.deadline();
        r.payload(PAYLOAD_BYTES);

        r.shader_part(1, &[self.cascades, TERRAIN_SHADER_VERSION]);
        exact_game_render_core::shader_baked_or!(r, Self::shader_source(self.cascades));

        let layout = [VertexFormat::Float32x3, VertexFormat::Float32x3];
        let (verts, idx) = self.build_mesh();
        self.geometry = Some(r.geometry(&layout, verts, Some(idx)));

        let depth = Pipeline::new(Role::DepthOnly, "terrain_depth_vs", &layout).cull_back();
        self.depth_pipeline = Some(r.pipeline(depth));

        let color = Pipeline::new(Role::Color, "terrain_vs", &layout)
            .fragment("terrain_fs")
            .cull_back()
            .linear();
        self.color_pipeline = Some(r.pipeline(color));

        if self.cascades > 0 {
            r.comparison_sampler(1, Filter::Linear);
            let mut sun_p = Pipeline::new(Role::Color, "terrain_vs", &layout)
                .fragment("terrain_fs_sun")
                .cull_back()
                .linear();
            for (n, name) in SHADOW_PASSES[..self.cascades as usize].iter().enumerate() {
                sun_p = sun_p.samples(n as u32, name, Sampled::Depth);
            }
            self.shadow_pipeline = Some(r.pipeline(sun_p));
        }
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        if out.view().is_some() {
            return;
        }
        for (owner, value) in changes.of::<TerrainPatch>() {
            match value {
                Some(patch) => {
                    patch.road.validate().expect("valid TerrainPatch road");
                    let bytes = patch.encode();
                    let id = match self.payload {
                        Some(id) => {
                            out.update_payload(id, &bytes);
                            id
                        }
                        None => {
                            let id = out.payload(&bytes);
                            self.payload = Some(id);
                            id
                        }
                    };
                    if let Some((prev, _)) = &self.held {
                        if prev != owner {
                            out.remove(prev, 0);
                        }
                    }
                    out.set(owner, 0, Draw::new(0).payload(id));
                    self.held = Some((owner.clone(), *patch));
                }
                None if self.held.as_ref().is_some_and(|(o, _)| o == owner) => {
                    out.remove(owner, 0);
                    self.held = None;
                }
                None => {}
            }
        }
    }

    fn until(&self, _view: ViewId) -> Option<Tick> {
        let moving = self
            .held
            .as_ref()
            .is_some_and(|(_, p)| p.cloud_packed[1][2].abs() > 1e-4);
        moving.then_some(Tick(u64::MAX))
    }

    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        let Some(geometry) = self.geometry else {
            return;
        };
        match role {
            Role::DepthOnly => {
                // Only write post.depth (never sun.* shadow cascades).
                if pass.name() == "post.depth" {
                    if let Some(p) = self.depth_pipeline {
                        pass.draw(Batch::new(p, geometry).keys(0..1));
                    }
                }
            }
            Role::Color => {
                if !matches!(pass.target(), PassTarget::Linear(..)) {
                    return;
                }
                let shadowed =
                    self.cascades > 0 && pass.reads(SHADOW_PASSES[(self.cascades - 1) as usize]);
                let pipeline = if shadowed {
                    self.shadow_pipeline
                } else {
                    self.color_pipeline
                };
                if let Some(p) = pipeline {
                    pass.draw(Batch::new(p, geometry).keys(0..1));
                }
            }
            _ => {}
        }
    }
}

#[cfg(all(test, not(exact_baked_shaders)))]
#[test]
fn terrain_shader_version_pins_source_digest() {
    let mut combined = String::new();
    for c in 0..=3 {
        combined.push_str(&ProceduralTerrain::shader_source(c));
    }
    let digest = exact_game_core::data::fnv1a(combined.as_bytes()) as u32;
    assert_eq!(
        TERRAIN_SHADER_VERSION, digest,
        "bump TERRAIN_SHADER_VERSION to 0x{digest:08x} when terrain WGSL changes"
    );
}
