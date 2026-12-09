//! Opt-in single-record multi-tier GPU-instanced wheat/prairie foliage field
//! producer (LLP 1228.003 D2). Leaf crate (`0 B` when unused, `P9`).
#![forbid(unsafe_code)]

#[cfg(not(exact_baked_shaders))]
use exact_game_3d::{shadow_receiver_wgsl, CLOUD_SHADOW_WGSL};
use exact_game_3d::{SceneLighting, SHADOW_PASSES};
use exact_game_core::{components, Owner, Tick, ViewId};
use exact_game_render_core::{
    Batch, Changes, Draw, Filter, GeometryId, Pass, PassTarget, PayloadId, Pipeline, PipelineId,
    Producer, Records, Registrar, Reported, Role, Sampled, VertexFormat, ViewMath,
};
use exact_game_terrain::RoadProfile;
#[cfg(not(exact_baked_shaders))]
use exact_game_terrain::ROAD_PROFILE_WGSL;

/// Maximum blades in a single [`FoliageField`] record (`21` vertices/blade).
pub const MAX_BLADE_COUNT: u32 = 160_000;
const VERTICES_PER_BLADE: u32 = 21;
const PAYLOAD_BYTES: usize = 20 * 16; // 20 vec4f = 320 bytes

/// Single-record multi-tier GPU-procedural wheat/grass field look.
///
/// Construct via [`FoliageField::from_lighting`] from the scene's single
/// authoritative [`SceneLighting`] (`P12`, zero `E0253`). At most one active
/// [`FoliageField`] per world is permitted (enforced fail-closed so `first_instance == 0`
/// works without `Capabilities::BASE_INSTANCE`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FoliageField {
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
    pub wind: [f32; 4],
    pub cloud_packed: [[f32; 4]; 3],
    pub road: RoadProfile,
    /// Outer field bounds `[min_x, min_z]` in metres.
    pub bounds_min_xz: [f32; 2],
    /// Outer field bounds `[max_x, max_z]` in metres.
    pub bounds_max_xz: [f32; 2],
    /// Camera-near hero tier centre XZ (metres).
    pub focus_xz: [f32; 2],
    /// Half-width (X) and forward depth (Z) of the dense foreground hero tier (metres).
    pub hero_extent_xz: [f32; 2],
    /// Total blade count (`1..=160_000`) split 60% hero / 40% far prairie in one draw.
    pub blade_count: u32,
    /// Mean stalk height in metres (typical `0.85..1.35`).
    pub blade_height: f32,
    /// Mean stalk width at base in metres (typical `0.045..0.08`).
    pub blade_width: f32,
    /// Backlit golden subsurface translucency multiplier (`0.0..=3.0`).
    pub translucency: f32,
    /// World XZ location of storm vortex for inward swirling stalk lean.
    pub vortex_xz: [f32; 2],
    /// Strength of vortex inflow pull (`0.0..=2.0`).
    pub vortex_pull: f32,
    /// Axis-aligned exclusion yard `[min_x, min_z, max_x, max_z]` (e.g. farmhouse footprint).
    pub exclude_yard: [f32; 4],
    /// Linear base stem albedo.
    pub base_colour: [f32; 3],
    /// Linear golden wheat-ear tip albedo.
    pub tip_colour: [f32; 3],
    /// Deterministic placement RNG seed.
    pub seed: u32,
}

impl FoliageField {
    /// Builds a [`FoliageField`] bound to the scene's single authoritative [`SceneLighting`].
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
            wind: lighting.atmosphere.wind,
            cloud_packed: lighting.cloud_shadow.packed(),
            road,
            bounds_min_xz: [-150.0, -210.0],
            bounds_max_xz: [150.0, 22.0],
            focus_xz: [0.0, 0.0],
            hero_extent_xz: [46.0, 62.0],
            blade_count: 100_000,
            blade_height: 1.05,
            blade_width: 0.06,
            translucency: 1.35,
            vortex_xz: [0.0, -200.0],
            vortex_pull: 0.55,
            exclude_yard: [1.0, 1.0, -1.0, -1.0], // disabled by default
            base_colour: [0.24, 0.165, 0.048],
            tip_colour: [0.68, 0.51, 0.16],
            seed: 1228,
        }
    }

    /// Validates field bounds, blade count, and dimensions fail-closed (`W1`, `P13`).
    pub fn validate(&self) -> Result<(), String> {
        self.road.validate()?;
        if self.blade_count == 0 || self.blade_count > MAX_BLADE_COUNT {
            return Err(format!(
                "FoliageField blade_count {} must be in 1..={MAX_BLADE_COUNT}",
                self.blade_count
            ));
        }
        if !(self.bounds_min_xz[0].is_finite()
            && self.bounds_min_xz[1].is_finite()
            && self.bounds_max_xz[0].is_finite()
            && self.bounds_max_xz[1].is_finite()
            && self.bounds_max_xz[0] > self.bounds_min_xz[0]
            && self.bounds_max_xz[1] > self.bounds_min_xz[1])
        {
            return Err("FoliageField requires finite bounds_min_xz < bounds_max_xz".into());
        }
        if !(self.blade_height.is_finite()
            && self.blade_width.is_finite()
            && self.blade_height > 0.0
            && self.blade_width > 0.0)
        {
            return Err(
                "FoliageField requires positive finite blade_height and blade_width".into(),
            );
        }
        Ok(())
    }

    fn encode(&self) -> [u8; PAYLOAD_BYTES] {
        let r = self.road.packed();
        let slots: [[f32; 4]; 20] = [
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
            self.wind,
            self.cloud_packed[0],
            self.cloud_packed[1],
            self.cloud_packed[2],
            r[0],
            r[1],
            [
                self.bounds_min_xz[0],
                self.bounds_min_xz[1],
                self.bounds_max_xz[0],
                self.bounds_max_xz[1],
            ],
            [
                self.focus_xz[0],
                self.focus_xz[1],
                self.blade_count as f32,
                self.seed as f32,
            ],
            [
                self.blade_height,
                self.blade_width,
                self.translucency.max(0.0),
                self.vortex_pull.max(0.0),
            ],
            [
                self.vortex_xz[0],
                self.vortex_xz[1],
                self.hero_extent_xz[0].max(8.0),
                self.hero_extent_xz[1].max(12.0),
            ],
            self.exclude_yard,
            [
                self.base_colour[0],
                self.base_colour[1],
                self.base_colour[2],
                0.0,
            ],
            [
                self.tip_colour[0],
                self.tip_colour[1],
                self.tip_colour[2],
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

components! { looks: [FoliageField], }
pub use self::list as foliage_list;

#[cfg(not(exact_baked_shaders))]
const FOLIAGE_WGSL: &str = include_str!("foliage.wgsl");
/// Deterministic shader-source version pinned to the combined `fnv1a` digest
/// across `cascades in 0..=3` by normal-build unit tests (`LLP 1233.000` D1.4).
pub(crate) const FOLIAGE_SHADER_VERSION: u32 = 0x7faa_5427;

/// Direct single-record GPU-instanced foliage producer (`Draw::count`).
pub struct FoliageFieldProducer {
    cascades: u32,
    dummy: Option<GeometryId>,
    base_depth: Option<PipelineId>,
    counted_depth: Option<PipelineId>,
    base_color: Option<PipelineId>,
    counted_color: Option<PipelineId>,
    counted_shadow: Option<PipelineId>,
    payload: Option<PayloadId>,
    held: Option<(Owner, FoliageField)>,
    #[cfg(debug_assertions)]
    seed_excess_work: bool,
}

impl FoliageFieldProducer {
    /// Creates a foliage producer configured for `cascades` (`0..=3`) matching `Solids::shadows`.
    pub fn new(cascades: u32) -> Self {
        assert!(cascades <= 3, "FoliageFieldProducer cascades must be 0..=3");
        Self {
            cascades,
            dummy: None,
            base_depth: None,
            counted_depth: None,
            base_color: None,
            counted_color: None,
            counted_shadow: None,
            payload: None,
            held: None,
            #[cfg(debug_assertions)]
            seed_excess_work: false,
        }
    }

    /// W10 seeded mutation: breaks O(1) CPU work by rewriting payload per blade group.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seeded_excess_work(mut self) -> Self {
        self.seed_excess_work = true;
        self
    }

    #[cfg(not(exact_baked_shaders))]
    pub(crate) fn shader_source(cascades: u32) -> String {
        let mut s = String::with_capacity(6144);
        s.push_str(CLOUD_SHADOW_WGSL);
        s.push('\n');
        s.push_str(ROAD_PROFILE_WGSL);
        s.push('\n');
        s.push_str(&shadow_receiver_wgsl(cascades));
        s.push('\n');
        s.push_str(FOLIAGE_WGSL);
        s
    }
}

impl Producer for FoliageFieldProducer {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("foliage-field");
        r.look::<FoliageField>();
        r.displayed_tick();
        r.deadline();
        r.payload(PAYLOAD_BYTES);

        r.shader_part(1, &[self.cascades, FOLIAGE_SHADER_VERSION]);
        exact_game_render_core::shader_baked_or!(r, Self::shader_source(self.cascades));

        let dummy_layout = [VertexFormat::Float32];
        self.dummy = Some(r.geometry(&dummy_layout, vec![0; 4], None));

        // Base + counted Role::DepthOnly pipelines (drawn ONLY on `post.depth`).
        self.base_depth = Some(r.pipeline(Pipeline::new(
            Role::DepthOnly,
            "foliage_depth_vs",
            &dummy_layout,
        )));
        self.counted_depth =
            Some(r.pipeline(Pipeline::new(Role::DepthOnly, "foliage_depth_vs", &[]).procedural()));

        // Base + counted Role::Color pipelines (unshadowed and shadowed).
        self.base_color = Some(
            r.pipeline(
                Pipeline::new(Role::Color, "foliage_vs", &dummy_layout)
                    .fragment("foliage_fs")
                    .linear(),
            ),
        );
        self.counted_color = Some(
            r.pipeline(
                Pipeline::new(Role::Color, "foliage_vs", &[])
                    .procedural()
                    .fragment("foliage_fs")
                    .linear(),
            ),
        );
        if self.cascades > 0 {
            r.comparison_sampler(1, Filter::Linear);
            let mut sun_p = Pipeline::new(Role::Color, "foliage_vs", &[])
                .procedural()
                .fragment("foliage_fs_sun")
                .linear();
            for (n, name) in SHADOW_PASSES[..self.cascades as usize].iter().enumerate() {
                sun_p = sun_p.samples(n as u32, name, Sampled::Depth);
            }
            self.counted_shadow = Some(r.pipeline(sun_p));
        }
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        if out.view().is_some() {
            return;
        }
        // Remove retired field first so owner replacement works cleanly.
        for (owner, value) in changes.of::<FoliageField>() {
            if value.is_none() && self.held.as_ref().is_some_and(|(o, _)| o == owner) {
                out.remove(owner, 0);
                self.held = None;
            }
        }
        for (owner, value) in changes.of::<FoliageField>() {
            let Some(field) = value else { continue };
            field.validate().expect("valid FoliageField");
            if let Some((prev, _)) = &self.held {
                assert!(
                    prev == owner,
                    "FoliageFieldProducer permits at most one active FoliageField per world"
                );
            }
            let bytes = field.encode();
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
            #[cfg(debug_assertions)]
            if self.seed_excess_work {
                // W10 seeded failure: scales CPU payload uploads with blade_count!
                for _ in 0..(field.blade_count / 1000).max(1) {
                    out.update_payload(id, &bytes);
                }
            }
            out.set(owner, 0, Draw::new(0).payload(id).count(field.blade_count));
            self.held = Some((owner.clone(), *field));
        }
    }

    fn until(&self, _view: ViewId) -> Option<Tick> {
        let moving = self
            .held
            .as_ref()
            .is_some_and(|(_, f)| f.wind[2].abs() > 1e-4 || f.cloud_packed[1][2].abs() > 1e-4);
        moving.then_some(Tick(u64::MAX))
    }

    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if self.held.is_none() {
            return;
        }
        let Some(dummy) = self.dummy else {
            return;
        };
        match role {
            Role::DepthOnly => {
                // Write `post.depth` only — never `sun.*` shadow passes (prevents 3x shadow vertex blowup).
                if pass.name() == "post.depth" {
                    if let (Some(base), Some(counted)) = (self.base_depth, self.counted_depth) {
                        pass.draw(
                            Batch::new(base, dummy)
                                .counted(counted, VERTICES_PER_BLADE)
                                .keys(0..1),
                        );
                    }
                }
            }
            Role::Color => {
                if !matches!(pass.target(), PassTarget::Linear(..)) {
                    return;
                }
                let shadowed =
                    self.cascades > 0 && pass.reads(SHADOW_PASSES[(self.cascades - 1) as usize]);
                let counted = if shadowed {
                    self.counted_shadow
                } else {
                    self.counted_color
                };
                if let (Some(base), Some(counted)) = (self.base_color, counted) {
                    pass.draw(
                        Batch::new(base, dummy)
                            .counted(counted, VERTICES_PER_BLADE)
                            .keys(0..1),
                    );
                }
            }
            _ => {}
        }
    }
}

#[cfg(all(test, not(exact_baked_shaders)))]
#[test]
fn foliage_shader_version_pins_source_digest() {
    let mut combined = String::new();
    for c in 0..=3 {
        combined.push_str(&FoliageFieldProducer::shader_source(c));
    }
    let digest = exact_game_core::data::fnv1a(combined.as_bytes()) as u32;
    assert_eq!(
        FOLIAGE_SHADER_VERSION, digest,
        "bump FOLIAGE_SHADER_VERSION to 0x{digest:08x} when foliage WGSL changes"
    );
}
