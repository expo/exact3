//! Direct far-plane HDR volumetric storm sky producer (LLP 1228.002 D1).

use exact_game_3d::SceneLighting;
#[cfg(not(exact_baked_shaders))]
use exact_game_3d::CLOUD_SHADOW_WGSL;
use exact_game_core::{components, Owner, Tick, ViewId};
use exact_game_render_core::{
    Batch, Changes, Draw, GeometryId, Pass, PassTarget, PayloadId, Pipeline, PipelineId, Producer,
    Records, Registrar, Reported, Role, VertexFormat, ViewMath,
};

const PAYLOAD_BYTES: usize = 16 * 16; // 16 vec4f = 256 bytes

/// World-scope volumetric sky and supercell storm cloud parameters.
///
/// Construct via [`StormSky::from_lighting`] from the scene's single authoritative
/// [`SceneLighting`] so `VolumetricSky` agrees on sun, environment, and cloud
/// shadows without duplicating render-core look ownership (`E0253`, `P12`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StormSky {
    /// Unit vector pointing toward the sun.
    pub toward_sun: [f32; 3],
    /// Direct sun illuminance (lux).
    pub sun_illuminance: f32,
    /// Linear sun RGB tint.
    pub sun_colour: [f32; 3],
    /// Sun disc angular radius in radians (`0.0` hides the disc).
    pub sun_disc: f32,
    /// Zenith clear sky radiance (cd/m²).
    pub zenith: [f32; 3],
    /// Horizon clear sky radiance (cd/m²).
    pub horizon: [f32; 3],
    /// Deep storm cloud underside / core radiance (cd/m²).
    pub storm_colour: [f32; 3],
    /// Warm sunlit horizon break glow radiance (cd/m²).
    pub horizon_glow_colour: [f32; 3],
    /// Strength of the sunlit horizon break (`0.0..=2.0`).
    pub horizon_glow: f32,
    /// Shared cloud-shadow / storm-front origin XZ (metres).
    pub origin_xz: [f32; 2],
    /// Unit horizontal axis pointing from sunlit break toward dark storm wall.
    pub storm_axis_xz: [f32; 2],
    /// Cloud deck coverage (`0.0..=1.0`).
    pub cloud_coverage: f32,
    /// Optical density multiplier of the supercell clouds.
    pub cloud_density: f32,
    /// Cloud base altitude in metres above y = 0.
    pub cloud_base_m: f32,
    /// Cloud top altitude in metres above y = 0.
    pub cloud_top_m: f32,
    /// Horizontal cloud noise frequency (`1/m`).
    pub cloud_scale: f32,
    /// Cloud advection speed (m/s). Non-zero requests continuous animation ticks.
    pub cloud_speed: f32,
    /// Dual-lobe silver-lining scatter boost (`0.0..=4.0`).
    pub silver_lining: f32,
    /// Shared cloud-shadow storm split (`0.0..=1.0`).
    pub storm_split: f32,
    /// Shared cloud-shadow minimum transmittance.
    pub min_transmittance: f32,
    /// Simulation tick rate in Hz (default `60.0`).
    pub tick_hz: f32,
}

impl StormSky {
    /// Builds a [`StormSky`] bound to the scene's single authoritative [`SceneLighting`].
    pub fn from_lighting(lighting: &SceneLighting) -> Self {
        let toward = (-lighting.sun.direction).normalize_or_zero();
        let cs = lighting.cloud_shadow;
        Self {
            toward_sun: [toward.x, toward.y, toward.z],
            sun_illuminance: lighting.sun.illuminance,
            sun_colour: lighting.sun.colour,
            sun_disc: lighting.environment.sun_disc,
            zenith: lighting.environment.zenith,
            horizon: lighting.environment.horizon,
            storm_colour: [1_400.0, 1_550.0, 2_100.0],
            horizon_glow_colour: [24_000.0, 15_500.0, 6_800.0],
            horizon_glow: 1.0,
            origin_xz: cs.origin_xz,
            storm_axis_xz: cs.storm_axis_xz,
            cloud_coverage: cs.coverage.max(0.55),
            cloud_density: 1.15,
            cloud_base_m: cs.cloud_base_m.max(90.0),
            cloud_top_m: (cs.cloud_base_m + 380.0).max(460.0),
            cloud_scale: cs.scale,
            cloud_speed: cs.speed,
            silver_lining: 1.6,
            storm_split: cs.storm_split,
            min_transmittance: cs.min_transmittance,
            tick_hz: cs.tick_hz.max(1.0),
        }
    }

    pub fn validate(&self) {
        let vec3s = [
            self.toward_sun,
            self.sun_colour,
            self.zenith,
            self.horizon,
            self.storm_colour,
            self.horizon_glow_colour,
        ];
        assert!(
            vec3s.iter().flatten().all(|v| v.is_finite()),
            "StormSky requires finite vector and colour parameters"
        );
        assert!(
            self.origin_xz.iter().all(|v| v.is_finite())
                && self.storm_axis_xz.iter().all(|v| v.is_finite()),
            "StormSky requires finite origin_xz and storm_axis_xz"
        );
        let scalars = [
            self.sun_illuminance,
            self.sun_disc,
            self.horizon_glow,
            self.cloud_coverage,
            self.cloud_density,
            self.cloud_base_m,
            self.cloud_top_m,
            self.cloud_scale,
            self.cloud_speed,
            self.silver_lining,
            self.storm_split,
            self.min_transmittance,
            self.tick_hz,
        ];
        assert!(
            scalars.iter().all(|v| v.is_finite()),
            "StormSky requires finite scalar parameters"
        );
        assert!(
            self.cloud_base_m > 0.0 && self.cloud_top_m > self.cloud_base_m,
            "StormSky requires 0 < cloud_base_m < cloud_top_m"
        );
        assert!(
            self.cloud_density >= 0.0,
            "StormSky requires non-negative finite cloud_density"
        );
        assert!(
            self.cloud_scale > 0.0,
            "StormSky requires positive finite cloud_scale"
        );
        assert!(
            self.tick_hz > 0.0,
            "StormSky requires positive finite tick_hz"
        );
    }

    fn encode(&self) -> [u8; PAYLOAD_BYTES] {
        let len = (self.storm_axis_xz[0] * self.storm_axis_xz[0]
            + self.storm_axis_xz[1] * self.storm_axis_xz[1])
            .sqrt();
        let axis = if len > 1e-5 {
            [self.storm_axis_xz[0] / len, self.storm_axis_xz[1] / len]
        } else {
            [1.0, 0.0]
        };
        let sun_len = (self.toward_sun[0] * self.toward_sun[0]
            + self.toward_sun[1] * self.toward_sun[1]
            + self.toward_sun[2] * self.toward_sun[2])
            .sqrt();
        let sun = if sun_len > 1e-5 {
            [
                self.toward_sun[0] / sun_len,
                self.toward_sun[1] / sun_len,
                self.toward_sun[2] / sun_len,
            ]
        } else {
            [-0.8, 0.25, -0.55]
        };
        let slots: [[f32; 4]; 16] = [
            [sun[0], sun[1], sun[2], self.sun_illuminance.max(0.0)],
            [
                self.sun_colour[0],
                self.sun_colour[1],
                self.sun_colour[2],
                self.sun_disc.max(0.0),
            ],
            [self.zenith[0], self.zenith[1], self.zenith[2], 0.0],
            [self.horizon[0], self.horizon[1], self.horizon[2], 0.0],
            [
                self.storm_colour[0],
                self.storm_colour[1],
                self.storm_colour[2],
                self.cloud_density.max(0.0),
            ],
            [
                self.horizon_glow_colour[0],
                self.horizon_glow_colour[1],
                self.horizon_glow_colour[2],
                self.horizon_glow.max(0.0),
            ],
            // Shared CloudShadow packed slots [6..9] matching exact_cloud_transmittance:
            [self.origin_xz[0], self.origin_xz[1], axis[0], axis[1]],
            [
                self.cloud_coverage.clamp(0.0, 1.0),
                self.cloud_scale.max(1e-5),
                self.cloud_speed,
                self.min_transmittance.clamp(0.0, 1.0),
            ],
            [
                self.storm_split.clamp(0.0, 1.0),
                self.cloud_base_m.max(10.0),
                self.tick_hz.max(1.0),
                self.cloud_top_m.max(self.cloud_base_m + 20.0),
            ],
            [self.silver_lining.max(0.0), 0.0, 0.0, 0.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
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

components! { looks: [StormSky], }
pub use self::list as sky_list;

#[cfg(not(exact_baked_shaders))]
const SKY_WGSL: &str = include_str!("sky.wgsl");
/// Deterministic shader-source version pinned to `fnv1a(VolumetricSky::shader_source()) as u32`
/// by normal-build unit tests (`LLP 1233.000` D1.4).
pub(crate) const SKY_SHADER_VERSION: u32 = 0xfa6d_ffd4;

/// Direct far-plane HDR sky and supercell cloud producer.
///
/// Register AFTER opaque producers (`Solids`, `ProceduralTerrain`, `FoliageField`)
/// and BEFORE `Particles3D` so Early-Z skips opaque fragments while sky-overlapping
/// particles draw cleanly on top. Pair with `Solids::no_sky()`.
#[derive(Default)]
pub struct VolumetricSky {
    pipeline: Option<PipelineId>,
    triangle: Option<GeometryId>,
    payload: Option<PayloadId>,
    held: Option<(Owner, StormSky)>,
}

impl VolumetricSky {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(not(exact_baked_shaders))]
    pub(crate) fn shader_source() -> String {
        let mut s = String::with_capacity(CLOUD_SHADOW_WGSL.len() + SKY_WGSL.len() + 64);
        s.push_str(CLOUD_SHADOW_WGSL);
        s.push('\n');
        s.push_str(SKY_WGSL);
        s
    }
}

impl Producer for VolumetricSky {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("volumetric-sky");
        r.look::<StormSky>();
        r.displayed_tick();
        r.deadline();
        r.payload(PAYLOAD_BYTES);

        r.shader_part(1, &[SKY_SHADER_VERSION]);
        exact_game_render_core::shader_baked_or!(r, Self::shader_source());

        let corners = [-1.0f32, -1.0, 3.0, -1.0, -1.0, 3.0];
        let bytes = corners.iter().flat_map(|f| f.to_le_bytes()).collect();
        self.triangle = Some(r.geometry(&[VertexFormat::Float32x2], bytes, None));
        let pipeline = Pipeline::new(Role::Color, "vsky_vertex", &[VertexFormat::Float32x2])
            .fragment("vsky_fragment")
            .depth_write(false)
            .linear();
        self.pipeline = Some(r.pipeline(pipeline));
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        if out.view().is_some() {
            return;
        }
        for (owner, value) in changes.of::<StormSky>() {
            match value {
                Some(sky) => {
                    sky.validate();
                    let bytes = sky.encode();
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
                    self.held = Some((owner.clone(), *sky));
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
            .is_some_and(|(_, s)| s.cloud_speed.abs() > 1e-4 && s.cloud_density > 1e-4);
        moving.then_some(Tick(u64::MAX))
    }

    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if role != Role::Color || !matches!(pass.target(), PassTarget::Linear(..)) {
            return;
        }
        let (Some(pipeline), Some(triangle)) = (self.pipeline, self.triangle) else {
            return;
        };
        pass.draw(Batch::new(pipeline, triangle).keys(0..1));
    }
}

#[cfg(all(test, not(exact_baked_shaders)))]
#[test]
fn sky_shader_version_pins_source_digest() {
    let digest = exact_game_core::data::fnv1a(VolumetricSky::shader_source().as_bytes()) as u32;
    assert_eq!(
        SKY_SHADER_VERSION, digest,
        "bump SKY_SHADER_VERSION to 0x{digest:08x} when sky WGSL changes"
    );
}
