//! Shared analytical cloud-shadow attenuation (`P11`) and single-source
//! [`SceneLighting`] bundle (`E0253`, `P12`) for LLP 1228.001 D2.

use crate::{Atmosphere, Environment, Fill, Sun};
#[cfg(not(exact_baked_shaders))]
use exact_game_core::data::{find, Replaced};
use exact_game_core::{components, Owner, Tick};
use exact_game_render_core::{Changes, PayloadId, Records, Registrar};

/// Analytical cloud-cover and storm-front shadow projection shared verbatim by
/// [`crate::Solids::cloud_shadow`], `exact-game-sky`, `exact-game-terrain`, and
/// `exact-game-foliage` (`P11`).
///
/// Default values produce transmittance `1.0` everywhere (clear sky).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloudShadow {
    /// World-space XZ origin of the storm-front shadow line (metres).
    pub origin_xz: [f32; 2],
    /// Horizontal direction from the sunlit clear break toward the brooding storm deck.
    pub storm_axis_xz: [f32; 2],
    /// Ambient cumulus cloud coverage (`0.0` clear .. `1.0` overcast).
    pub coverage: f32,
    /// Cloud noise spatial frequency in `1/m` (typical `0.004..0.015`).
    pub scale: f32,
    /// Cloud drift speed along `storm_axis_xz` in metres per second (`0.0` static).
    pub speed: f32,
    /// Minimum direct-sun transmittance inside dense storm shadow (`0.0..=1.0`).
    pub min_transmittance: f32,
    /// Strength of the asymmetric storm-front half-plane shadow (`0.0` uniform .. `1.0` stark split).
    pub storm_split: f32,
    /// Altitude of the projected cloud base in metres (typical `80.0..240.0`).
    pub cloud_base_m: f32,
    /// Simulation tick rate in Hz turning displayed ticks into seconds (default `60.0`).
    pub tick_hz: f32,
}

impl Default for CloudShadow {
    fn default() -> Self {
        Self {
            origin_xz: [0.0, 0.0],
            storm_axis_xz: [1.0, 0.0],
            coverage: 0.0,
            scale: 0.008,
            speed: 0.0,
            min_transmittance: 1.0,
            storm_split: 0.0,
            cloud_base_m: 120.0,
            tick_hz: 60.0,
        }
    }
}

impl CloudShadow {
    /// Packs `CloudShadow` into three `vec4f` uniforms matching [`CLOUD_SHADOW_WGSL`].
    pub fn packed(&self) -> [[f32; 4]; 3] {
        let len = (self.storm_axis_xz[0] * self.storm_axis_xz[0]
            + self.storm_axis_xz[1] * self.storm_axis_xz[1])
            .sqrt();
        let axis = if len > 1e-5 {
            [self.storm_axis_xz[0] / len, self.storm_axis_xz[1] / len]
        } else {
            [1.0, 0.0]
        };
        [
            [self.origin_xz[0], self.origin_xz[1], axis[0], axis[1]],
            [
                self.coverage.clamp(0.0, 1.0),
                self.scale.max(1e-5),
                self.speed,
                self.min_transmittance.clamp(0.0, 1.0),
            ],
            [
                self.storm_split.clamp(0.0, 1.0),
                self.cloud_base_m.max(10.0),
                self.tick_hz.max(1.0),
                0.0,
            ],
        ]
    }
}

/// Single-source scene lighting bundle constructed once in `present` so `Solids`
/// and opt-in sibling producers (`VolumetricSky`, `ProceduralTerrain`,
/// `FoliageField`) share calibrated sun, fill, environment, wind, and cloud
/// shadows without duplicate look ownership (`E0253`, `P12`).
#[derive(Clone, Debug, PartialEq)]
pub struct SceneLighting {
    pub sun: Sun,
    pub fill: Fill,
    pub environment: Environment,
    pub atmosphere: Atmosphere,
    pub cloud_shadow: CloudShadow,
}

components! {
    looks: [CloudShadow],
}
pub use self::list as cloud_shadow_list;

/// Pure parameterised WGSL cloud-shadow transmittance helper (`P11`).
///
/// Depends on no producer-private buffers so `Solids::cloud_shadow()`,
/// `VolumetricSky`, `ProceduralTerrain`, and `FoliageField` share one law.
#[cfg(exact_baked_shaders)]
pub const CLOUD_SHADOW_WGSL: &str = "";

#[cfg(not(exact_baked_shaders))]
pub const CLOUD_SHADOW_WGSL: &str = r#"
fn exact_cloud_hash(p: vec2f) -> f32 {
    let q = fract(p * vec2f(123.34, 456.21));
    let d = dot(q, q + vec2f(45.32));
    return fract(d * (q.x + q.y));
}

fn exact_cloud_noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec2f(3.0) - 2.0 * f);
    let a = exact_cloud_hash(i);
    let b = exact_cloud_hash(i + vec2f(1.0, 0.0));
    let c = exact_cloud_hash(i + vec2f(0.0, 1.0));
    let d = exact_cloud_hash(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn exact_cloud_fbm(p: vec2f) -> f32 {
    var v = 0.0;
    var a = 0.52;
    var q = p;
    let rot = mat2x2f(vec2f(0.8, 0.6), vec2f(-0.6, 0.8));
    for (var i = 0; i < 3; i++) {
        v += a * exact_cloud_noise(q);
        q = rot * q * 2.07 + vec2f(17.3, 9.1);
        a *= 0.5;
    }
    return v;
}

fn exact_cloud_transmittance(
    world_pos: vec3f,
    toward_sun: vec3f,
    time_s: f32,
    p0: vec4f,
    p1: vec4f,
    p2: vec4f,
) -> f32 {
    let coverage = clamp(p1.x, 0.0, 1.0);
    let split = clamp(p2.x, 0.0, 1.0);
    if (coverage <= 1e-4 && split <= 1e-4) {
        return 1.0;
    }
    let axis_raw = p0.zw;
    let axis = normalize(axis_raw + vec2f(select(0.0, 1.0, dot(axis_raw, axis_raw) < 1e-6), 0.0));
    let cloud_base = max(p2.y, 10.0);
    let dy = max(cloud_base - world_pos.y, 0.0);
    let proj = min(dy / max(toward_sun.y, 0.28), 140.0);
    let cloud_xz = world_pos.xz + toward_sun.xz * proj;
    let scale = max(p1.y, 1e-5);
    let drift = axis * (p1.z * time_s * scale);
    let n = exact_cloud_fbm(cloud_xz * scale + drift);
    // Anchor the storm-front split directly around origin_xz in world space so low sun angles
    // never push the shadow front off-screen, modulated organically by cloud drift noise.
    let front_d = dot(world_pos.xz - p0.xy, axis);
    let front_mask = smoothstep(-14.0, 28.0, front_d + (n - 0.5) * 26.0) * split;
    let lo = 1.0 - coverage;
    let cumulus = smoothstep(lo, lo + 0.34, n) * coverage;
    let occ = clamp(max(front_mask, cumulus * 0.72), 0.0, 1.0);
    return mix(1.0, clamp(p1.w, 0.0, 1.0), occ);
}
"#;

#[derive(Default)]
pub(crate) struct CloudShadows {
    slot: Option<PayloadId>,
    held: Option<(Owner, CloudShadow)>,
}

pub(crate) struct Hooks {
    pub register: fn(&mut CloudShadows, &mut Registrar<'_>, &mut Option<PayloadId>, &[u8; 128]),
    #[cfg(not(exact_baked_shaders))]
    pub text: fn(&CloudShadows, &mut String),
    pub sync: fn(&mut CloudShadows, &Changes<'_>, &mut Records<'_>),
    pub until: fn(&CloudShadows) -> Option<Tick>,
}

pub(crate) static HOOKS: Hooks = Hooks {
    register: CloudShadows::register,
    #[cfg(not(exact_baked_shaders))]
    text: CloudShadows::text,
    sync: CloudShadows::sync,
    until: CloudShadows::until,
};

impl CloudShadows {
    pub(crate) fn register(
        &mut self,
        r: &mut Registrar<'_>,
        light: &mut Option<PayloadId>,
        initial_light: &[u8; 128],
    ) {
        r.look::<CloudShadow>();
        r.displayed_tick();
        r.deadline();
        if light.is_none() {
            *light = Some(r.payload_record(initial_light));
        }
        let slot = r.payload_record(&encode(&CloudShadow::default()));
        r.shader_part(17, &[1, slot.index()]);
        self.slot = Some(slot);
    }

    #[cfg(not(exact_baked_shaders))]
    pub(crate) fn text(&self, text: &mut String) {
        let index = self.slot.expect("cloud shadow registered").index();
        text.push_str(CLOUD_SHADOW_WGSL);
        text.push_str(&format!(
            r#"
const LIT_CLOUD_SHADOW: u32 = {index}u;
fn lit_cloud_shadow(world_pos: vec3f, toward_sun: vec3f) -> f32 {{
    let cs = lit_payloads[LIT_CLOUD_SHADOW].v;
    let tick_hz = max(cs[2].z, 1.0);
    let time_s = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / tick_hz;
    return exact_cloud_transmittance(world_pos, toward_sun, time_s, cs[0], cs[1], cs[2]);
}}
"#
        ));
        let anchor = "fn lit_shade(in: LitOut, front: bool, sun: f32) -> vec4f {";
        assert!(find(text, anchor).is_some(), "lit_shade header");
        *text = text.replaced(
            anchor,
            "fn lit_shade(in: LitOut, front: bool, sun_in: f32) -> vec4f {
    let sun = sun_in * lit_cloud_shadow(in.world, lit_payloads[LIT_LIGHTS].v[0].xyz);",
        );
    }

    pub(crate) fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        if out.view().is_some() {
            return;
        }
        let mut changed = false;
        for (owner, value) in changes.of::<CloudShadow>() {
            match value {
                Some(cs) => {
                    self.held = Some((owner.clone(), *cs));
                    changed = true;
                }
                None if self.held.as_ref().is_some_and(|(o, _)| o == owner) => {
                    self.held = None;
                    changed = true;
                }
                None => {}
            }
        }
        if changed {
            if let Some(id) = self.slot {
                let cs = self
                    .held
                    .as_ref()
                    .map_or_else(CloudShadow::default, |(_, c)| *c);
                out.update_payload(id, &encode(&cs));
            }
        }
    }

    pub(crate) fn until(&self) -> Option<Tick> {
        let moving = self.held.as_ref().is_some_and(|(_, c)| {
            c.speed.abs() > 1e-4 && (c.coverage > 1e-4 || c.storm_split > 1e-4)
        });
        moving.then_some(Tick(u64::MAX))
    }
}

fn encode(c: &CloudShadow) -> [u8; 128] {
    let p = c.packed();
    let mut out = [0u8; 128];
    for (row, vec) in p.iter().enumerate() {
        for (col, float) in vec.iter().enumerate() {
            let at = (row * 4 + col) * 4;
            out[at..at + 4].copy_from_slice(&float.to_le_bytes());
        }
    }
    out
}
