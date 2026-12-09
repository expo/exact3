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
    /// Creates a terrain producer configured for `cascades` (`0..=3`) matching `Solids::shadows`.
    pub fn new(
        cascades: u32,
        min_xz: [f32; 2],
        max_xz: [f32; 2],
        seg_x: u32,
        seg_z: u32,
        road: RoadProfile,
    ) -> Self {
        assert!(cascades <= 3, "ProceduralTerrain cascades must be 0..=3");
        assert!(
            min_xz[0].is_finite()
                && min_xz[1].is_finite()
                && max_xz[0].is_finite()
                && max_xz[1].is_finite()
                && max_xz[0] > min_xz[0]
                && max_xz[1] > min_xz[1],
            "ProceduralTerrain requires finite min_xz < max_xz"
        );
        assert!(
            seg_x >= 1 && seg_z >= 1,
            "ProceduralTerrain requires seg_x >= 1 and seg_z >= 1"
        );
        road.validate().expect("valid RoadProfile");
        Self {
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
        }
    }

    fn build_mesh(&self) -> (Vec<u8>, Vec<u32>) {
        let nx = self.seg_x as usize + 1;
        let nz = self.seg_z as usize + 1;
        let dx = (self.max_xz[0] - self.min_xz[0]) / self.seg_x as f32;
        let dz = (self.max_xz[1] - self.min_xz[1]) / self.seg_z as f32;
        let mut heights = vec![0.0f32; nx * nz];
        for iz in 0..nz {
            let z = self.min_xz[1] + dz * iz as f32;
            for ix in 0..nx {
                let x = self.min_xz[0] + dx * ix as f32;
                heights[iz * nx + ix] = self.road.elevation(x, z);
            }
        }
        let mut vertices = Vec::with_capacity(nx * nz * 24);
        for iz in 0..nz {
            let z = self.min_xz[1] + dz * iz as f32;
            let zm = iz.saturating_sub(1);
            let zp = (iz + 1).min(nz - 1);
            let span_z = ((zp - zm) as f32 * dz).max(1e-5);
            for ix in 0..nx {
                let x = self.min_xz[0] + dx * ix as f32;
                let xm = ix.saturating_sub(1);
                let xp = (ix + 1).min(nx - 1);
                let span_x = ((xp - xm) as f32 * dx).max(1e-5);
                let y = heights[iz * nx + ix];
                let dydx = (heights[iz * nx + xp] - heights[iz * nx + xm]) / span_x;
                let dydz = (heights[zp * nx + ix] - heights[zm * nx + ix]) / span_z;
                let n = Vec3::new(-dydx, 1.0, -dydz).normalize_or_zero();
                for f in [x, y, z, n.x, n.y, n.z] {
                    vertices.extend_from_slice(&f.to_le_bytes());
                }
            }
        }
        let mut indices = Vec::with_capacity(self.seg_x as usize * self.seg_z as usize * 6);
        for iz in 0..self.seg_z {
            for ix in 0..self.seg_x {
                let a = iz * nx as u32 + ix;
                let b = a + 1;
                let c = a + nx as u32;
                let d = c + 1;
                indices.extend([a, c, b, b, c, d]);
            }
        }
        (vertices, indices)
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
